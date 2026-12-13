//! `urllib.request.urlopen` of CPython 3.13 as `core/ems.py` calls it for the
//! notification of a finished optimization (`_post_notification`):
//!
//! ```python
//! request = urllib.request.Request(url, data=json.dumps(event).encode("utf-8"),
//!                                  headers={"Content-Type": "application/json"},
//!                                  method="POST")
//! with urllib.request.urlopen(request, timeout=5.0) as response:
//!     response.read()
//! ```
//!
//! The call site logs `str()` of any exception, so what counts is the request on the
//! wire, success or failure, and that text: [`urlopen`] sends what `AbstractHTTPHandler`
//! and `http.client` send (the headers in their order, `Connection: close`), follows
//! the redirects `HTTPRedirectHandler` follows, raises `HTTPError` for an answer outside
//! 200 to 299, and reads the body as `HTTPResponse.read()` does. Over the connection code
//! of the requests port: TLS (verified with the bundled Mozilla roots, where urllib reads
//! the store of the system), and the limits of size and time. Proxies from the
//! environment are refused, as for requests.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use eos_time::pystr;

use crate::error::{Class, Error, Result};
use crate::headers::Headers;
use crate::tls;
use crate::url::{urljoin, urlparse};
use crate::wire::{
    self, Buffer, ConnectError, HeadError, MAX_ANSWER_TIME, MAXLINE, Seconds, SockError, Stream,
};

/// `urllib.request.Request(url, data=data, headers=headers, method=method)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlRequest {
    /// `url`.
    pub url: String,
    /// `data`: the body.
    pub data: Option<Vec<u8>>,
    /// `headers`, in order.
    pub headers: Vec<(String, String)>,
    /// `method`; `None`: POST with data, else GET.
    pub method: Option<String>,
}

/// What `urlopen` answers, with the body `read()` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlResponse {
    /// `status`.
    pub status: u16,
    /// `reason`.
    pub reason: String,
    /// `url` (`geturl()`): the URL of the last request, after redirects.
    pub url: String,
    /// `headers`, in order, as `http.client` read them.
    pub headers: Vec<(String, String)>,
    /// `read()`.
    pub body: Vec<u8>,
}

/// `URLError(reason)`: `<urlopen error {reason}>`.
fn url_error(reason: &str) -> Error {
    Error::new(Class::UrlError, format!("<urlopen error {reason}>"))
}

/// An exception of `http.client` that `urlopen` lets through.
fn http_client(class: &'static str, message: String) -> Error {
    if class == "RemoteDisconnected" {
        Error::new(Class::RemoteDisconnected, message)
    } else {
        Error::new(Class::HttpException(class), message)
    }
}

/// A socket error that `urlopen` lets through while it reads the answer.
fn raw_socket(error: &SockError) -> Error {
    match error {
        SockError::Timeout => Error::new(Class::TimeoutError, "timed out"),
        SockError::Limit(text) | SockError::Tls(text) => Error::new(Class::OsError, text.clone()),
        other => match other.text() {
            Ok(text) => Error::new(Class::OsError, text),
            Err(error) => error,
        },
    }
}

/// `str.title()` of an ASCII header name (`do_open` titles every name).
fn title(name: &str) -> Result<String> {
    if !name.is_ascii() {
        return Err(Error::unported("a header name beyond ASCII for urllib"));
    }
    let mut out = String::with_capacity(name.len());
    let mut after_letter = false;
    for c in name.chars() {
        if c.is_ascii_alphabetic() {
            out.push(if after_letter {
                c.to_ascii_lowercase()
            } else {
                c.to_ascii_uppercase()
            });
            after_letter = true;
        } else {
            out.push(c);
            after_letter = false;
        }
    }
    Ok(out)
}

/// `str.capitalize()` of an ASCII header name (`Request.add_header`).
fn capitalize(name: &str) -> Result<String> {
    if !name.is_ascii() {
        return Err(Error::unported("a header name beyond ASCII for urllib"));
    }
    let mut chars = name.chars();
    Ok(match chars.next() {
        Some(first) => {
            first.to_ascii_uppercase().to_string() + &chars.as_str().to_ascii_lowercase()
        }
        None => String::new(),
    })
}

/// The parts of a URL as `Request` splits them (`_splittype`, `_splittag`, `_splithost`).
struct Target {
    /// `full_url` without the fragment.
    url: String,
    fragment: Option<String>,
    scheme: String,
    /// `host`, unquoted, with the port as the URL writes it.
    host: String,
    /// `selector`.
    selector: String,
}

fn split_target(url: &str) -> Result<Target> {
    // `unwrap`: `<URL:...>` and `<...>` around the URL.
    let mut url = pystr::strip(url).to_owned();
    if url.starts_with('<') && url.ends_with('>') && url.len() >= 2 {
        url = pystr::strip(&url[1..url.len() - 1]).to_owned();
    }
    if let Some(rest) = url.strip_prefix("URL:") {
        url = pystr::strip(rest).to_owned();
    }
    let (url, fragment) = match url.split_once('#') {
        Some((before, after)) => (before.to_owned(), Some(after.to_owned())),
        None => (url, None),
    };
    // `_splittype`: `([^/:]+):(.*)`.
    let (scheme, rest) = match url.split_once(':') {
        Some((scheme, rest)) if !scheme.is_empty() && !scheme.contains('/') => {
            (scheme.to_ascii_lowercase(), rest.to_owned())
        }
        _ => {
            return Err(Error::new(
                Class::ValueError,
                format!("unknown url type: {}", pystr::repr(&url)),
            ));
        }
    };
    // `_splithost`: `//([^/#?]*)(.*)`.
    let (host, selector) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find(['/', '#', '?']).unwrap_or(after.len());
            let (host, path) = after.split_at(end);
            let path = if !path.is_empty() && !path.starts_with('/') {
                format!("/{path}")
            } else {
                path.to_owned()
            };
            (crate::url::unquote(host), path)
        }
        None => (String::new(), rest),
    };
    Ok(Target {
        url,
        fragment,
        scheme,
        host,
        selector,
    })
}

impl Target {
    /// `full_url`: with the fragment again.
    fn full_url(&self) -> String {
        match &self.fragment {
            Some(fragment) => format!("{}#{fragment}", self.url),
            None => self.url.clone(),
        }
    }
}

/// `HTTPConnection._get_hostport(host, None)`.
fn host_port(host: &str, default_port: u16) -> Result<(String, u16)> {
    let i = host.rfind(':');
    let j = host.rfind(']');
    let (name, port) = match i {
        Some(i) if j.is_none_or(|j| i > j) => {
            let digits = &host[i + 1..];
            let port = if digits.is_empty() {
                default_port
            } else {
                pystr::int(digits)
                    .ok()
                    .and_then(|n| n.to_string().parse::<u16>().ok())
                    .ok_or_else(|| {
                        Error::new(
                            Class::HttpException("InvalidURL"),
                            format!("nonnumeric port: '{digits}'"),
                        )
                    })?
            };
            (&host[..i], port)
        }
        _ => (host, default_port),
    };
    let name = name
        .strip_prefix('[')
        .and_then(|n| n.strip_suffix(']'))
        .unwrap_or(name);
    Ok((name.to_owned(), port))
}

/// `quote(url, encoding="iso-8859-1", safe=string.punctuation)` of a redirect target.
fn quote_location(url: &str) -> Result<String> {
    let mut out = String::with_capacity(url.len());
    for c in url.chars() {
        let code = u32::from(c);
        if c.is_ascii_alphanumeric() || c.is_ascii_punctuation() {
            out.push(c);
        } else if code <= 0xff {
            out.push_str(&format!("%{code:02X}"));
        } else {
            return Err(Error::unported(
                "a redirect target beyond Latin-1 (a UnicodeEncodeError of urllib)",
            ));
        }
    }
    Ok(out)
}

/// One exchange: the head of the answer, the body still to read.
struct Answer {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    head: wire::Head,
    buffer: Buffer,
    stream: Stream,
    method: String,
}

impl Answer {
    /// `read()`.
    fn body(mut self) -> Result<Vec<u8>> {
        read_body(&mut self.buffer, &mut self.stream, &self.head, &self.method)
    }
}

/// `AbstractHTTPHandler.do_open` and `HTTPResponse.read()` of one request.
fn exchange(
    method: &str,
    target: &Target,
    user_headers: &[(String, String)],
    data: Option<&[u8]>,
    timeout: Duration,
) -> Result<Answer> {
    // `do_request_`: what the handler adds (`unredirected_hdrs`), in order.
    if target.host.is_empty() {
        return Err(url_error("no host given"));
    }
    let has = |name: &str| user_headers.iter().any(|(n, _)| n == name);
    let mut added: Vec<(String, String)> = Vec::new();
    if let Some(data) = data {
        if !has("Content-type") {
            added.push((
                "Content-type".to_owned(),
                "application/x-www-form-urlencoded".to_owned(),
            ));
        }
        if !has("Content-length") && !has("Transfer-encoding") {
            added.push(("Content-length".to_owned(), data.len().to_string()));
        }
    }
    if !has("Host") {
        added.push(("Host".to_owned(), target.host.clone()));
    }
    if !has("User-agent") {
        added.push(("User-agent".to_owned(), "Python-urllib/3.13".to_owned()));
    }
    // `do_open`: the added ones, then the caller's, `Connection: close`, all titled.
    let mut headers = Headers::new();
    for (name, value) in added.iter().chain(user_headers.iter()) {
        let name = title(name)?;
        if !headers.contains(&name) {
            headers.set(name, value.clone());
        }
    }
    headers.set("Connection".to_owned(), "close".to_owned());

    let default_port = if target.scheme == "https" { 443 } else { 80 };
    let (host, port) = host_port(&target.host, default_port)?;
    if !host.is_ascii() {
        return Err(Error::unported("a host beyond ASCII for urllib (IDNA)"));
    }
    let selector = if target.selector.is_empty() {
        "/".to_owned()
    } else {
        target.selector.clone()
    };
    if let Some(bad) = selector.chars().find(|&c| c <= ' ' || c == '\x7f') {
        return Err(Error::new(
            Class::HttpException("InvalidURL"),
            format!(
                "URL can't contain control characters. {} (found at least {})",
                pystr::repr(&selector),
                pystr::repr(&bad.to_string())
            ),
        ));
    }
    let bytes = request_bytes(method, &selector, &headers, data)?;

    // `h.request(...)`: connect and send; an `OSError` becomes `URLError`.
    let tcp = match wire::connect(&host, port, Some(timeout)) {
        Ok(tcp) => tcp,
        Err(ConnectError::Sock(error)) => {
            return Err(url_error(&match error {
                SockError::Timeout => "timed out".to_owned(),
                other => other.text()?,
            }));
        }
        Err(ConnectError::Resolve(text)) => return Err(url_error(&text)),
        Err(ConnectError::NoAddress) => {
            return Err(url_error("getaddrinfo returns an empty list"));
        }
    };
    let mut stream = Stream::plain(tcp);
    if target.scheme == "https" {
        let config =
            tls::default_config().map_err(|text| url_error(&format!("EOS TLS: {text}")))?;
        match stream.handshake(Arc::clone(&config), &host, Some(timeout)) {
            Ok(()) => {}
            Err(SockError::Timeout) => return Err(url_error("timed out")),
            Err(SockError::Tls(text)) => return Err(url_error(&text)),
            Err(other) => return Err(url_error(&other.text()?)),
        }
    }
    stream.set_timeouts(Some(timeout));
    if let Err(error) = stream.write_all(&bytes) {
        match error.raw_os_error() {
            // BrokenPipeError and ECONNRESET: the answer may still be readable.
            Some(32 | 104) => {}
            _ => return Err(url_error(&SockError::from_io(&error).text()?)),
        }
    }

    // `h.getresponse()`: its exceptions pass unchanged.
    let mut buffer = Buffer::new(Some(timeout));
    let head = match wire::read_head(&mut buffer, &mut stream) {
        Ok(head) => head,
        Err(HeadError::Sock(error)) => return Err(raw_socket(&error)),
        Err(HeadError::Http(class, message)) => return Err(http_client(class, message)),
    };
    Ok(Answer {
        status: head.status,
        reason: head.reason.clone(),
        headers: head.message.clone(),
        head,
        buffer,
        stream,
        method: method.to_owned(),
    })
}

/// The bytes `HTTPConnection.request(method, selector, data, headers)` writes.
fn request_bytes(
    method: &str,
    selector: &str,
    headers: &Headers,
    data: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let names: Vec<String> = headers
        .items()
        .iter()
        .map(|(n, _)| pystr::lower(n))
        .collect();
    let has = |name: &str| names.iter().any(|n| n == name);
    // `putrequest` encodes the request line as ASCII before anything is sent.
    let request_line = format!("{method} {selector} HTTP/1.1");
    let mut lines: Vec<Vec<u8>> = vec![crate::error::encode_below("ascii", &request_line, 128)?];
    let mut put = |name: &str, value: &str| -> Result<()> {
        let mut line = crate::error::encode_below("ascii", name, 128)?;
        line.extend_from_slice(b": ");
        line.extend(crate::error::encode_below("latin-1", value, 256)?);
        lines.push(line);
        Ok(())
    };
    if !has("accept-encoding") {
        put("Accept-Encoding", "identity")?;
    }
    if !has("content-length") && !has("transfer-encoding") {
        match data {
            Some(data) => put("Content-Length", &data.len().to_string())?,
            None => {
                if ["PATCH", "POST", "PUT"].contains(&pystr::upper(method).as_str()) {
                    put("Content-Length", "0")?;
                }
            }
        }
    }
    for (name, value) in headers.items() {
        put(name, value)?;
    }
    let mut out = lines.join(&b"\r\n"[..]);
    out.extend_from_slice(b"\r\n\r\n");
    if let Some(data) = data {
        out.extend_from_slice(data);
    }
    Ok(out)
}

/// `str(IncompleteRead(partial, expected))`.
fn incomplete(read: usize, expected: Option<usize>) -> Error {
    let text = match expected {
        Some(expected) => format!("IncompleteRead({read} bytes read, {expected} more expected)"),
        None => format!("IncompleteRead({read} bytes read)"),
    };
    Error::new(Class::HttpException("IncompleteRead"), text)
}

/// `HTTPResponse.read()` of `http.client`, with the length rules of `begin()`.
fn read_body(
    buffer: &mut Buffer,
    stream: &mut Stream,
    head: &wire::Head,
    method: &str,
) -> std::result::Result<Vec<u8>, Error> {
    let chunked = wire::message_get(&head.message, "transfer-encoding")
        .is_some_and(|value| pystr::lower(value) == "chunked");
    let mut length = if chunked {
        None
    } else {
        wire::message_get(&head.message, "content-length")
            .filter(|value| !value.is_empty())
            .and_then(|value| pystr::int(value).ok())
            .and_then(|n| {
                // A negative length is none; one beyond 2**64 is beyond any limit.
                let text = n.to_string();
                (!text.starts_with('-')).then(|| text.parse::<u64>().unwrap_or(u64::MAX))
            })
    };
    if head.status == 204 || head.status == 304 || (100..200).contains(&head.status) {
        length = Some(0);
    }
    if method == "HEAD" {
        return Ok(Vec::new());
    }
    let read = |buffer: &mut Buffer, stream: &mut Stream, n: usize| {
        buffer.read(stream, n).map_err(|e| raw_socket(&e))
    };
    if chunked {
        let mut value: Vec<u8> = Vec::new();
        let mut first = true;
        loop {
            if !first {
                let crlf = read(buffer, stream, 2)?;
                if crlf.len() < 2 {
                    return Err(incomplete(value.len(), None));
                }
            }
            first = false;
            let line = buffer
                .readline(stream, MAXLINE + 1)
                .map_err(|e| raw_socket(&e))?;
            if line.len() > MAXLINE {
                return Err(Error::new(
                    Class::HttpException("LineTooLong"),
                    "got more than 65536 bytes when reading chunk size",
                ));
            }
            let size = match line.iter().position(|&b| b == b';') {
                Some(at) => &line[..at],
                None => &line[..],
            };
            let size = match wire::int_base16(size) {
                None => return Err(incomplete(value.len(), None)),
                Some(Err(error)) => return Err(error),
                Some(Ok(size)) => size,
            };
            if size == 0 {
                loop {
                    let line = buffer
                        .readline(stream, MAXLINE + 1)
                        .map_err(|e| raw_socket(&e))?;
                    if line.len() > MAXLINE {
                        return Err(Error::new(
                            Class::HttpException("LineTooLong"),
                            "got more than 65536 bytes when reading trailer line",
                        ));
                    }
                    if line.is_empty() || line.as_slice() == b"\r\n" || line.as_slice() == b"\n" {
                        return Ok(value);
                    }
                }
            }
            let want = usize::try_from(size).unwrap_or(usize::MAX);
            if value.len().saturating_add(want) > wire::MAX_ANSWER_BYTES {
                return Err(Error::new(Class::OsError, wire::too_large()));
            }
            let data = read(buffer, stream, want)?;
            if data.len() < want {
                return Err(incomplete(value.len(), None));
            }
            value.extend(data);
        }
    }
    match length {
        Some(length) => {
            let want = usize::try_from(length).unwrap_or(usize::MAX);
            if want > wire::MAX_ANSWER_BYTES {
                return Err(Error::new(Class::OsError, wire::too_large()));
            }
            let data = read(buffer, stream, want)?;
            if data.len() < want {
                return Err(incomplete(data.len(), Some(want - data.len())));
            }
            Ok(data)
        }
        None => {
            let mut data = Vec::new();
            loop {
                let piece = read(buffer, stream, 65536)?;
                if piece.is_empty() {
                    return Ok(data);
                }
                data.extend(piece);
            }
        }
    }
}

/// `urllib.request.urlopen(request, timeout=timeout)` and `response.read()`.
///
/// # Errors
///
/// As `urlopen` raises: `URLError` (`<urlopen error ...>`) for what fails before the
/// request is sent (no host, a refused or timed-out connect, a failed name lookup, TLS),
/// `HTTPError` (`HTTP Error <code>: <reason>`) for an answer outside 200 to 299 and a
/// redirect urllib does not follow, the exceptions of `http.client` (`RemoteDisconnected`,
/// `BadStatusLine`, `IncompleteRead`, ...) and `TimeoutError("timed out")` while the
/// answer is read, `ValueError` for a URL without a scheme. `Unported` for proxies from
/// the environment, a timeout that is not positive and hosts beyond ASCII.
pub fn urlopen(request: &UrlRequest, timeout: Option<Seconds>) -> Result<UrlResponse> {
    let proxies: Vec<String> = std::env::vars_os()
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, _)| name.to_string_lossy().to_lowercase())
        .filter(|name| name.ends_with("_proxy") && name != "no_proxy")
        .collect();
    if !proxies.is_empty() {
        return Err(Error::unported(format!(
            "proxies of the environment, which urllib would follow, are not ported: {}",
            proxies.join(", ")
        )));
    }
    let timeout = match timeout {
        None => MAX_ANSWER_TIME,
        Some(seconds) => seconds
            .duration()
            .ok()
            .filter(|d| !d.is_zero())
            .ok_or_else(|| Error::unported(format!("a timeout of {}", seconds.repr())))?,
    };
    let mut target = split_target(&request.url)?;
    let mut method = request.method.clone().unwrap_or_else(|| {
        if request.data.is_some() {
            "POST"
        } else {
            "GET"
        }
        .to_owned()
    });
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in &request.headers {
        let name = capitalize(name)?;
        match headers.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1.clone_from(value),
            None => headers.push((name, value.clone())),
        }
    }
    let mut data = request.data.clone();
    let mut visited: HashMap<String, usize> = HashMap::new();
    loop {
        if !matches!(target.scheme.as_str(), "http" | "https") {
            return Err(Error::unported(format!(
                "the scheme {} for urllib (only http and https)",
                pystr::repr(&target.scheme)
            )));
        }
        let answer = exchange(&method, &target, &headers, data.as_deref(), timeout)?;
        if (200..300).contains(&answer.status) {
            return Ok(UrlResponse {
                status: answer.status,
                reason: answer.reason.clone(),
                url: target.full_url(),
                headers: answer.headers.clone(),
                body: answer.body()?,
            });
        }
        let status = answer.status;
        let http_error = |reason: &str| {
            Error::new(
                Class::UrllibHttpError,
                format!("HTTP Error {status}: {reason}"),
            )
        };
        if ![301, 302, 303, 307, 308].contains(&answer.status) {
            return Err(http_error(&answer.reason));
        }
        // `http_error_302`.
        let location = wire::message_get(&answer.headers, "location")
            .or_else(|| wire::message_get(&answer.headers, "uri"));
        let Some(location) = location else {
            return Err(http_error(&answer.reason));
        };
        let mut parts = urlparse(location, "")?;
        if !matches!(parts.scheme.as_str(), "http" | "https" | "ftp" | "") {
            return Err(http_error(&format!(
                "{} - Redirection to url '{location}' is not allowed",
                answer.reason
            )));
        }
        if parts.path.is_empty() && !parts.netloc.is_empty() {
            parts.path = "/".to_owned();
        }
        let next = urljoin(&target.full_url(), &quote_location(&parts.geturl())?)?;
        // `redirect_request`.
        let code = status;
        let follow = ([301, 302, 303, 307, 308].contains(&code)
            && (method == "GET" || method == "HEAD"))
            || ([301, 302, 303].contains(&code) && method == "POST");
        if !follow {
            return Err(http_error(&answer.reason));
        }
        let next = next.replace(' ', "%20");
        let count = visited.get(&next).copied().unwrap_or(0);
        if count >= 4 || visited.len() >= 10 {
            return Err(http_error(&format!(
                "The HTTP server returned a redirect error that would lead to an infinite \
                 loop.\nThe last 30x error message was:\n{}",
                answer.reason
            )));
        }
        visited.insert(next.clone(), count + 1);
        // `fp.read()` of the redirect, then the new request: GET (HEAD stays), without
        // data and the content headers.
        answer.body()?;
        method = if method == "HEAD" { "HEAD" } else { "GET" }.to_owned();
        headers.retain(|(name, _)| {
            let name = pystr::lower(name);
            name != "content-length" && name != "content-type"
        });
        data = None;
        target = split_target(&next)?;
    }
}
