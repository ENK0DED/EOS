//! `server/containerhealthcheck.py`: the container probe and the publication of the
//! port it probes.
//!
//! The probe reads the port from the file named by `EOS_HEALTHCHECK_PORT_FILE` and asks
//! `GET http://127.0.0.1:<port>/v1/health` without a proxy, as urllib does (3 s timeout):
//! the answer read as `http.client` reads it, the redirects followed as urllib's opener
//! follows them. If nothing accepts a connection there, it asks `[::1]`: a server on `::`
//! accepts only IPv6, and the reference then reports it as unhealthy. Its error texts are those of Python: `KeyError`, `OSError`
//! (`[Errno n] text: 'path'`), `int()` (`invalid literal ...`, the digit limit),
//! `UnicodeDecodeError`, `URLError`, `HTTPError`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eos_time::pystr;
use num_bigint::BigInt;

use crate::cli::py_int;
use crate::pyurl;

/// `PORT_FILE_ENV`.
pub const PORT_FILE_ENV: &str = "EOS_HEALTHCHECK_PORT_FILE";

/// The timeout of the probe.
const TIMEOUT: Duration = Duration::from_secs(3);

/// `str(OSError)` of an I/O error: `[Errno n] text`, with `: 'path'` when it has one.
fn os_error(error: &std::io::Error, path: Option<&Path>) -> String {
    let Some(code) = error.raw_os_error() else {
        return error.to_string();
    };
    let shown = error.to_string();
    let text = shown
        .strip_suffix(&format!(" (os error {code})"))
        .unwrap_or(&shown)
        .to_owned();
    match path {
        Some(path) => format!(
            "[Errno {code}] {text}: {}",
            pystr::repr(&path.to_string_lossy())
        ),
        None => format!("[Errno {code}] {text}"),
    }
}

/// `int(text)` with the `ValueError` text of CPython.
fn int_of(text: &str) -> Result<BigInt, String> {
    if let Some(number) = py_int(text) {
        return Ok(number);
    }
    // `py_int` refuses more than 4300 digits; CPython names the count.
    let body = text.trim().trim_start_matches(['+', '-']);
    let digits = body.chars().filter(|c| *c != '_').count();
    if digits > 4300
        && body
            .chars()
            .all(|c| c == '_' || pystr::decimal_value(c).is_some())
    {
        let unlimited: String = body
            .chars()
            .filter(|c| *c != '_')
            .take(4300)
            .collect::<String>();
        if py_int(&unlimited).is_some() {
            return Err(format!(
                "Exceeds the limit (4300 digits) for integer string conversion: value has \
                 {digits} digits; use sys.set_int_max_str_digits() to increase the limit"
            ));
        }
    }
    // `%.200R`: the repr cut to 200 characters.
    let shown: String = pystr::repr(text).chars().take(200).collect();
    Err(format!("invalid literal for int() with base 10: {shown}"))
}

/// `str(Path(text))`: empty and `.` parts dropped, a trailing slash dropped, `.` for
/// nothing; two leading slashes stay two.
fn pathlib_str(text: &str) -> String {
    let root = if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = text
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let joined = format!("{root}{}", parts.join("/"));
    if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}

/// `Path.read_text(encoding="utf-8")`: universal newlines.
fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|error| os_error(&error, Some(path)))?;
    let text = pystr::decode_utf8(&bytes).map_err(|error| error.message)?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// What the probe ends with: the exit status and what it wrote to stderr.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// 0: healthy.
    pub status: i32,
    /// `EOS healthcheck failed: <error>` and a newline, or nothing.
    pub stderr: String,
}

fn failed(message: &str) -> Outcome {
    Outcome {
        status: 1,
        stderr: format!("EOS healthcheck failed: {message}\n"),
    }
}

/// Why the probe failed.
enum Failure {
    /// An exception `main` catches (`KeyError`, `OSError`, `ValueError`): its text.
    Caught(String),
    /// The same if there is no connection.
    Unreachable(String),
    /// An exception `main` does not catch (`http.client.HTTPException`): Python ends with
    /// its traceback and status 1; the port writes the class and a text of its own.
    Uncaught(&'static str, String),
}

/// `_MAXLINE` of `http.client`.
const MAX_LINE: usize = 65_536;
/// `_MAXHEADERS` of `http.client`.
const MAX_HEADERS: usize = 100;
/// `HTTPRedirectHandler.max_repeats`.
const MAX_REPEATS: u32 = 4;
/// `HTTPRedirectHandler.max_redirections`.
const MAX_REDIRECTIONS: usize = 10;
/// `HTTPRedirectHandler.inf_msg`.
const INFINITE_LOOP: &str = "The HTTP server returned a redirect error that would lead to an \
                             infinite loop.\nThe last 30x error message was:\n";

/// `str(OSError)` of an error while reading the answer (`TimeoutError: timed out`).
fn read_failure(error: &std::io::Error) -> Failure {
    if matches!(
        error.kind(),
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
    ) {
        Failure::Caught("timed out".to_owned())
    } else {
        Failure::Caught(os_error(error, None))
    }
}

/// Bytes as Latin-1 text.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| char::from(byte)).collect()
}

/// The answer of a server as `http.client.HTTPResponse.begin` leaves it.
struct Answer {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    reader: BufReader<TcpStream>,
}

impl Answer {
    /// `self.headers.get(name)`: the first header of that name, any case.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(found, _)| found.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// `response.read()`, discarded: by `Content-Length`, chunked, or until the close.
    fn read_body(&mut self) -> Result<(), Failure> {
        let chunked = self
            .header("transfer-encoding")
            .is_some_and(|value| value.eq_ignore_ascii_case("chunked"));
        if chunked {
            return self.read_chunked();
        }
        let length = if matches!(self.status, 100..=199 | 204 | 304) {
            Some(0)
        } else {
            self.header("content-length")
                .and_then(py_int)
                .and_then(|length| u64::try_from(length).ok())
        };
        match length {
            Some(length) => self.skip(length),
            None => self.skip_to_end(),
        }
    }

    /// `response.read()` without a length: everything up to the close, discarded.
    fn skip_to_end(&mut self) -> Result<(), Failure> {
        let mut chunk = [0u8; 8192];
        while self
            .reader
            .read(&mut chunk)
            .map_err(|error| read_failure(&error))?
            > 0
        {}
        Ok(())
    }

    /// `_safe_read(amount)`, discarded: `IncompleteRead` before `amount` bytes.
    fn skip(&mut self, amount: u64) -> Result<(), Failure> {
        let mut left = amount;
        let mut chunk = [0u8; 8192];
        while left > 0 {
            let want = usize::try_from(left.min(chunk.len() as u64)).unwrap_or(chunk.len());
            let count = self
                .reader
                .read(&mut chunk[..want])
                .map_err(|error| read_failure(&error))?;
            if count == 0 {
                return Err(Failure::Uncaught(
                    "IncompleteRead",
                    format!("{} bytes read", amount - left),
                ));
            }
            left -= count as u64;
        }
        Ok(())
    }

    /// `_read_chunked()`, discarded.
    fn read_chunked(&mut self) -> Result<(), Failure> {
        loop {
            let line = read_line(&mut self.reader)?;
            let line = latin1(&line);
            let size = line.split(';').next().unwrap_or_default();
            let size = pystr::strip(size);
            let digits = size
                .strip_prefix("0x")
                .or_else(|| size.strip_prefix("0X"))
                .unwrap_or(size);
            let Ok(size) = u64::from_str_radix(&digits.replace('_', ""), 16) else {
                return Err(Failure::Uncaught(
                    "IncompleteRead",
                    "0 bytes read".to_owned(),
                ));
            };
            if size == 0 {
                // `_read_and_discard_trailer`.
                loop {
                    let trailer = read_line(&mut self.reader)?;
                    if matches!(trailer.as_slice(), b"\r\n" | b"\n" | b"") {
                        return Ok(());
                    }
                }
            }
            self.skip(size)?;
            self.skip(2)?;
        }
    }
}

/// `fp.readline(_MAXLINE + 1)`: `LineTooLong` beyond `_MAXLINE`.
fn read_line(reader: &mut BufReader<TcpStream>) -> Result<Vec<u8>, Failure> {
    let mut line = Vec::new();
    let limit = u64::try_from(MAX_LINE + 1).unwrap_or(u64::MAX);
    (&mut *reader)
        .take(limit)
        .read_until(b'\n', &mut line)
        .map_err(|error| read_failure(&error))?;
    if line.len() > MAX_LINE {
        return Err(Failure::Uncaught("LineTooLong", "line".to_owned()));
    }
    Ok(line)
}

/// `_read_headers(fp)`: the lines up to the empty one, at most `_MAXHEADERS`.
fn read_headers(reader: &mut BufReader<TcpStream>) -> Result<Vec<String>, Failure> {
    let mut lines = Vec::new();
    loop {
        let line = read_line(reader)?;
        if matches!(line.as_slice(), b"\r\n" | b"\n" | b"") {
            return Ok(lines);
        }
        lines.push(latin1(&line));
        if lines.len() > MAX_HEADERS {
            return Err(Failure::Uncaught(
                "HTTPException",
                format!("got more than {MAX_HEADERS} headers"),
            ));
        }
    }
}

/// `str.split(None, 2)`: up to three words split at Python white space.
fn split3(text: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut rest = text.trim_start_matches(pystr::is_space);
    while !rest.is_empty() {
        if words.len() == 2 {
            words.push(rest.trim_end_matches(pystr::is_space));
            break;
        }
        let end = rest.find(pystr::is_space).unwrap_or(rest.len());
        words.push(&rest[..end]);
        rest = rest[end..].trim_start_matches(pystr::is_space);
    }
    words
}

/// `HTTPResponse._read_status()`: version, status and reason of a status line.
fn read_status(reader: &mut BufReader<TcpStream>) -> Result<(u16, String), Failure> {
    let line = read_line(reader)?;
    if line.is_empty() {
        // `RemoteDisconnected`, an `OSError`.
        return Err(Failure::Caught(
            "Remote end closed connection without response".to_owned(),
        ));
    }
    let text = latin1(&line);
    let words = split3(&text);
    let bad = || Failure::Uncaught("BadStatusLine", pystr::repr(&text));
    let (version, status, reason) = match words.as_slice() {
        [version, status, reason] => (*version, *status, *reason),
        [version, status] => (*version, *status, ""),
        _ => return Err(bad()),
    };
    if !version.starts_with("HTTP/") {
        return Err(bad());
    }
    let status = py_int(status)
        .and_then(|status| u16::try_from(status).ok())
        .filter(|status| (100..=999).contains(status))
        .ok_or_else(bad)?;
    if version != "HTTP/1.0" && !version.starts_with("HTTP/1.") {
        return Err(Failure::Uncaught("UnknownProtocol", pystr::repr(version)));
    }
    Ok((status, pystr::strip(reason).to_owned()))
}

/// The headers of `parse_headers` as `email`'s compat32 policy reads them: the name up
/// to the first `:`, the value without leading blanks, folded lines joined; a line
/// without a colon is dropped.
fn parse_headers(lines: &[String]) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = headers.last_mut() {
                value.push_str(line);
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((
                name.to_owned(),
                value.trim_start_matches([' ', '\t']).to_owned(),
            ));
        }
    }
    headers
}

/// An `http` URL of the probe: where to connect and what to ask for.
struct Target {
    /// `req.host`: the netloc, also the `Host` header.
    host: String,
    /// The address and port `http.client` connects to.
    address: (String, u16),
    /// `req.selector`: path and query.
    selector: String,
}

/// `Request(url)` and `HTTPConnection._get_hostport` for an `http` URL.
fn target(url: &str) -> Result<Target, Failure> {
    let parts = pyurl::urlsplit(url).map_err(|error| Failure::Caught(error.0))?;
    if parts.scheme != "http" {
        // `https` and `ftp` targets of a redirect: the port has no TLS or FTP client.
        return Err(Failure::Caught(format!(
            "<urlopen error the probe follows no redirect to {}>",
            parts.scheme
        )));
    }
    let host = pyurl::unquote(&parts.netloc);
    let (name, port) = match (host.rfind(':'), host.rfind(']')) {
        (Some(colon), close) if close.is_none_or(|close| colon > close) => {
            let text = &host[colon + 1..];
            let port = if text.is_empty() {
                80
            } else {
                match py_int(text).map(u16::try_from) {
                    Some(Ok(port)) => port,
                    Some(Err(_)) => {
                        return Err(Failure::Uncaught(
                            "OverflowError",
                            "getsockaddrarg: port must be 0-65535.".to_owned(),
                        ));
                    }
                    None => return Err(Failure::Caught(format!("nonnumeric port: '{text}'"))),
                }
            };
            (host[..colon].to_owned(), port)
        }
        _ => (host.clone(), 80),
    };
    let name = name
        .strip_prefix('[')
        .and_then(|name| name.strip_suffix(']'))
        .map_or(name.clone(), str::to_owned);
    let mut selector = parts.path.clone();
    if !parts.query.is_empty() {
        selector.push('?');
        selector.push_str(&parts.query);
    }
    if selector.is_empty() {
        selector.push('/');
    }
    Ok(Target {
        host,
        address: (name, port),
        selector,
    })
}

/// `opener.open(url, timeout=3)` up to the headers of the answer: connect, send the
/// request urllib sends, skip `100 Continue` answers, read the status and the headers.
fn open(url: &str) -> Result<Answer, Failure> {
    let target = target(url)?;
    let url_error = |error: &std::io::Error| {
        if error.kind() == std::io::ErrorKind::TimedOut {
            "<urlopen error timed out>".to_owned()
        } else if error.raw_os_error().is_some() {
            format!("<urlopen error {}>", os_error(error, None))
        } else {
            format!("<urlopen error {error}>")
        }
    };
    let addresses: Vec<SocketAddr> = (target.address.0.as_str(), target.address.1)
        .to_socket_addrs()
        .map_err(|error| Failure::Caught(url_error(&error)))?
        .collect();
    // `socket.create_connection`: each address in turn, the last error raised.
    let mut last = std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "getaddrinfo returns an empty list",
    );
    let mut connected = None;
    for address in addresses {
        match TcpStream::connect_timeout(&address, TIMEOUT) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(error) => last = error,
        }
    }
    let mut stream = connected.ok_or_else(|| Failure::Unreachable(url_error(&last)))?;
    let _ = stream.set_read_timeout(Some(TIMEOUT));
    let _ = stream.set_write_timeout(Some(TIMEOUT));
    let request = format!(
        "GET {} HTTP/1.1\r\nAccept-Encoding: identity\r\nHost: {}\r\n\
         User-Agent: Python-urllib/3.13\r\nConnection: close\r\n\r\n",
        target.selector, target.host
    );
    stream
        .write_all(
            &request
                .chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect::<Vec<u8>>(),
        )
        .map_err(|error| Failure::Caught(url_error(&error)))?;
    let mut reader = BufReader::new(stream);
    loop {
        let (status, reason) = read_status(&mut reader)?;
        let lines = read_headers(&mut reader)?;
        if status != 100 {
            return Ok(Answer {
                status,
                reason,
                headers: parse_headers(&lines),
                reader,
            });
        }
    }
}

/// `quote(url, encoding="iso-8859-1", safe=string.punctuation)` of a Latin-1 text.
fn quote_url(url: &str) -> String {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        if c.is_ascii_alphanumeric() || c.is_ascii_punctuation() {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", u32::from(c) & 0xff));
        }
    }
    out
}

/// `urllib.parse.urljoin(base, url)` for the `http` URL of the last request.
fn urljoin(base: &str, url: &str) -> String {
    if url.is_empty() {
        return base.to_owned();
    }
    let (Ok(base_parts), Ok(mut parts)) = (pyurl::urlsplit(base), pyurl::urlsplit(url)) else {
        return url.to_owned();
    };
    if parts.scheme.is_empty() {
        parts.scheme.clone_from(&base_parts.scheme);
    }
    if parts.scheme != base_parts.scheme || !matches!(parts.scheme.as_str(), "http" | "https") {
        return url.to_owned();
    }
    if !parts.netloc.is_empty() {
        return pyurl::urlunsplit(&parts);
    }
    parts.netloc.clone_from(&base_parts.netloc);
    if parts.path.is_empty() {
        parts.path.clone_from(&base_parts.path);
        if parts.query.is_empty() {
            parts.query.clone_from(&base_parts.query);
        }
        return pyurl::urlunsplit(&parts);
    }
    let mut base_segments: Vec<&str> = base_parts.path.split('/').collect();
    if base_segments.last().is_some_and(|last| !last.is_empty()) {
        base_segments.pop();
    }
    let segments: Vec<&str> = if parts.path.starts_with('/') {
        parts.path.split('/').collect()
    } else {
        let mut joined = base_segments;
        joined.extend(parts.path.split('/'));
        // `segments[1:-1] = filter(None, segments[1:-1])`.
        let count = joined.len();
        joined
            .iter()
            .enumerate()
            .filter(|(index, segment)| *index == 0 || *index + 1 == count || !segment.is_empty())
            .map(|(_, segment)| *segment)
            .collect()
    };
    let mut resolved: Vec<&str> = Vec::new();
    for segment in &segments {
        match *segment {
            ".." => {
                resolved.pop();
            }
            "." => {}
            other => resolved.push(other),
        }
    }
    if segments
        .last()
        .is_some_and(|last| matches!(*last, "." | ".."))
    {
        resolved.push("");
    }
    let path = resolved.join("/");
    parts.path = if path.is_empty() {
        "/".to_owned()
    } else {
        path
    };
    pyurl::urlunsplit(&parts)
}

/// `HTTPRedirectHandler.http_error_30x` up to the new URL: `Ok(None)` when the answer
/// names no target (the `HTTPError` of the status follows).
fn redirect_target(answer: &Answer, url: &str) -> Result<Option<String>, Failure> {
    let Some(location) = answer.header("location").or_else(|| answer.header("uri")) else {
        return Ok(None);
    };
    let mut parts = pyurl::urlsplit(location).map_err(|error| Failure::Caught(error.0))?;
    if !matches!(parts.scheme.as_str(), "http" | "https" | "ftp" | "") {
        return Err(Failure::Caught(format!(
            "HTTP Error {}: {} - Redirection to url '{location}' is not allowed",
            answer.status, answer.reason
        )));
    }
    if parts.path.is_empty() && !parts.netloc.is_empty() {
        parts.path = "/".to_owned();
    }
    let quoted = quote_url(&pyurl::urlunsplit(&parts));
    Ok(Some(urljoin(url, &quoted)))
}

/// The status of the final answer to `GET /v1/health` on the port, after the redirects
/// urllib's opener follows (301, 302, 303, 307 and 308, at most 4 visits of one URL and
/// 10 redirects); an `HTTPError` for any status outside 200–299.
fn get_health(port: u16) -> Result<u16, Failure> {
    let mut url = format!("http://127.0.0.1:{port}/v1/health");
    let mut visited: Option<Vec<(String, u32)>> = None;
    let mut first = Some(open(&url).or_else(|failure| {
        let Failure::Unreachable(message) = failure else {
            return Err(failure);
        };
        url = format!("http://[::1]:{port}/v1/health");
        open(&url).map_err(|failure| match failure {
            Failure::Unreachable(_) => Failure::Unreachable(message),
            failure => failure,
        })
    }));
    loop {
        let mut answer = first.take().unwrap_or_else(|| open(&url))?;
        if (200..300).contains(&answer.status) {
            return Ok(answer.status);
        }
        let http_error = |answer: &Answer, reason: &str| {
            Failure::Caught(format!("HTTP Error {}: {reason}", answer.status))
        };
        if !matches!(answer.status, 301 | 302 | 303 | 307 | 308) {
            return Err(http_error(&answer, &answer.reason));
        }
        let Some(next) = redirect_target(&answer, &url)? else {
            return Err(http_error(&answer, &answer.reason));
        };
        let seen = visited.get_or_insert_with(Vec::new);
        let repeats = seen
            .iter()
            .find(|(found, _)| *found == next)
            .map_or(0, |(_, count)| *count);
        if repeats >= MAX_REPEATS || seen.len() >= MAX_REDIRECTIONS {
            return Err(http_error(
                &answer,
                &format!("{INFINITE_LOOP}{}", answer.reason),
            ));
        }
        match seen.iter_mut().find(|(found, _)| *found == next) {
            Some((_, count)) => *count += 1,
            None => seen.push((next.clone(), 1)),
        }
        answer.read_body()?;
        // `Request(newurl)` drops the fragment from what it asks for.
        url = match next.split_once('#') {
            Some((without, _)) => without.to_owned(),
            None => next,
        };
    }
}

/// `main()` with the value of `EOS_HEALTHCHECK_PORT_FILE`.
#[must_use]
pub fn main(port_file: Option<&str>) -> Outcome {
    let Some(port_file) = port_file else {
        return failed(&pystr::repr(PORT_FILE_ENV));
    };
    let text = match read_text(Path::new(&pathlib_str(port_file))) {
        Ok(text) => text,
        Err(message) => return failed(&message),
    };
    let port = match int_of(&text) {
        Ok(port) => port,
        Err(message) => return failed(&message),
    };
    let Some(port) = u16::try_from(&port).ok().filter(|port| *port >= 1) else {
        return failed(&format!("Invalid server port: {port}"));
    };
    match get_health(port) {
        Ok(status) => Outcome {
            status: i32::from(status != 200),
            stderr: String::new(),
        },
        Err(Failure::Caught(message) | Failure::Unreachable(message)) => failed(&message),
        Err(Failure::Uncaught(class, text)) => Outcome {
            status: 1,
            stderr: format!("EOS healthcheck failed: http.client.{class}: {text}\n"),
        },
    }
}

/// A name for the temporary file, as `tempfile` makes them (`tmp` and 8 characters).
fn temporary_name(attempt: u32) -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789_";
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos())
        ^ u128::from(std::process::id()) << 64
        ^ u128::from(attempt) << 32;
    let mut state = seed;
    let mut name = String::from("tmp");
    for _ in 0..8 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let index = usize::try_from((state >> 64) % LETTERS.len() as u128).unwrap_or(0);
        name.push(char::from(LETTERS[index]));
    }
    name
}

/// `publish_port(port)` with the value of `EOS_HEALTHCHECK_PORT_FILE`: the port written
/// to a temporary file (mode 0600) in the folder of the file, then moved over it.
///
/// # Errors
///
/// The `OSError` of making the folder, writing or moving the file.
pub fn publish_port(port: &BigInt, port_file: Option<&str>) -> std::io::Result<()> {
    let Some(port_file) = port_file.filter(|name| !name.is_empty()) else {
        return Ok(());
    };
    // `Path(filename)`: the same lexical normalization as the probe's reading.
    let path = PathBuf::from(pathlib_str(port_file));
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    std::fs::create_dir_all(&folder)?;
    let mut attempt = 0;
    let (temporary, mut output) = loop {
        let candidate = folder.join(temporary_name(attempt));
        // `NamedTemporaryFile` makes its file with mode 0600.
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 100 => {
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    };
    let written = output
        .write_all(port.to_string().as_bytes())
        .and_then(|()| output.flush());
    drop(output);
    let result = written.and_then(|()| std::fs::rename(&temporary, &path));
    // `temporary_path.unlink(missing_ok=True)` in `finally`.
    let _ = std::fs::remove_file(&temporary);
    result
}
