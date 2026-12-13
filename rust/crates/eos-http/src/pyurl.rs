//! The functions of Python 3.13's `urllib.parse` that uvicorn, Starlette and `eos.py` call:
//! `urlsplit`, `urlunsplit`, `SplitResult.hostname`, `unquote`, `unquote_to_bytes`, `quote`
//! and `parse_qsl`.
//!
//! Every function works on `str` values that the HTTP layer has already decoded, so the
//! text arguments are Rust `String`s. A lone surrogate cannot reach them: uvicorn decodes
//! the path with UTF-8 and `errors="replace"`, Starlette the query the same way and the
//! headers with latin-1.

/// `urllib.parse._WHATWG_C0_CONTROL_OR_SPACE`.
fn is_c0_control_or_space(c: char) -> bool {
    c <= ' '
}

/// `urllib.parse.scheme_chars`.
fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// `urllib.parse.uses_netloc`.
const USES_NETLOC: [&str; 25] = [
    "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https", "shttp",
    "snews", "prospero", "rtsp", "rtsps", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs", "git",
    "git+ssh", "ws",
];

/// `uses_netloc` ends with `"wss"`, one entry more than fits the line above.
fn uses_netloc(scheme: &str) -> bool {
    USES_NETLOC.contains(&scheme) || scheme == "wss"
}

/// The five parts of `urllib.parse.SplitResult`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SplitResult {
    /// `scheme`, lower case.
    pub scheme: String,
    /// `netloc`.
    pub netloc: String,
    /// `path`.
    pub path: String,
    /// `query`, without `?`.
    pub query: String,
    /// `fragment`, without `#`.
    pub fragment: String,
}

/// The error of `urlsplit`: `ValueError` with its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlError(pub String);

impl std::fmt::Display for UrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl SplitResult {
    /// `SplitResult.geturl()`, that is `urlunsplit(self)`.
    pub fn geturl(&self) -> String {
        urlunsplit(self)
    }

    /// `SplitResult._hostinfo`: the host and the port text of the netloc.
    fn hostinfo(&self) -> (&str, Option<&str>) {
        let hostinfo = match self.netloc.rfind('@') {
            Some(at) => &self.netloc[at + 1..],
            None => self.netloc.as_str(),
        };
        let (hostname, port) = match hostinfo.find('[') {
            Some(open) => {
                let bracketed = &hostinfo[open + 1..];
                let (hostname, rest) = match bracketed.find(']') {
                    Some(close) => (&bracketed[..close], &bracketed[close + 1..]),
                    None => (bracketed, ""),
                };
                let port = rest.find(':').map_or("", |colon| &rest[colon + 1..]);
                (hostname, port)
            }
            None => match hostinfo.find(':') {
                Some(colon) => (&hostinfo[..colon], &hostinfo[colon + 1..]),
                None => (hostinfo, ""),
            },
        };
        (hostname, (!port.is_empty()).then_some(port))
    }

    /// `SplitResult.hostname`: lower case, without brackets; the zone of a scoped IPv6
    /// address keeps its case. `None` for an empty host.
    pub fn hostname(&self) -> Option<String> {
        let (hostname, _) = self.hostinfo();
        if hostname.is_empty() {
            return None;
        }
        Some(match hostname.find('%') {
            Some(percent) => format!(
                "{}{}",
                eos_time::pystr::lower(&hostname[..percent]),
                &hostname[percent..]
            ),
            None => eos_time::pystr::lower(hostname),
        })
    }
}

/// `urllib.parse._splitnetloc(url, 2)`.
fn split_netloc(url: &str) -> (&str, &str) {
    let rest = &url[2..];
    let end = rest
        .find(['/', '?', '#'])
        .map_or(url.len(), |found| found + 2);
    (&url[2..end], &url[end..])
}

/// `urllib.parse.urlsplit(url)` of Python 3.13 (`allow_fragments=True`, no default scheme).
///
/// The HTTP layer splits only URLs that Starlette built from a `host` header its pattern
/// accepted (`request::parse_host_header`), whose brackets hold a valid IPv6 address or an
/// IPvFuture literal, or from the address the server listens on. So the port leaves out
/// `_check_bracketed_netloc` and `_checknetloc` (NFKC of non-ASCII netlocs), which cannot
/// fail for such a netloc.
///
/// # Errors
///
/// `ValueError: Invalid IPv6 URL` for a netloc with an unbalanced bracket.
pub fn urlsplit(url: &str) -> Result<SplitResult, UrlError> {
    let url = url.trim_start_matches(is_c0_control_or_space);
    let mut url: String = url
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut result = SplitResult::default();
    if let Some(colon) = url.find(':') {
        let first = url.chars().next();
        if colon > 0
            && first.is_some_and(|c| c.is_ascii_alphabetic())
            && url[..colon].chars().all(is_scheme_char)
        {
            result.scheme = url[..colon].to_ascii_lowercase();
            url = url[colon + 1..].to_owned();
        }
    }
    if url.starts_with("//") {
        let (netloc, rest) = split_netloc(&url);
        let open = netloc.contains('[');
        let close = netloc.contains(']');
        if open != close {
            return Err(UrlError("Invalid IPv6 URL".to_owned()));
        }
        result.netloc = netloc.to_owned();
        url = rest.to_owned();
    }
    if let Some(hash) = url.find('#') {
        result.fragment = url[hash + 1..].to_owned();
        url.truncate(hash);
    }
    if let Some(question) = url.find('?') {
        result.query = url[question + 1..].to_owned();
        url.truncate(question);
    }
    result.path = url;
    Ok(result)
}

/// `urllib.parse.urlunsplit(parts)` of Python 3.13.
pub fn urlunsplit(parts: &SplitResult) -> String {
    let mut url = parts.path.clone();
    if !parts.netloc.is_empty() {
        if !url.is_empty() && !url.starts_with('/') {
            url.insert(0, '/');
        }
        url = format!("//{}{url}", parts.netloc);
    } else if url.starts_with("//")
        || (!parts.scheme.is_empty()
            && uses_netloc(&parts.scheme)
            && (url.is_empty() || url.starts_with('/')))
    {
        url = format!("//{url}");
    }
    if !parts.scheme.is_empty() {
        url = format!("{}:{url}", parts.scheme);
    }
    if !parts.query.is_empty() {
        url.push('?');
        url.push_str(&parts.query);
    }
    if !parts.fragment.is_empty() {
        url.push('#');
        url.push_str(&parts.fragment);
    }
    url
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `urllib.parse.unquote_to_bytes(text)`: every `%XX` with two hex digits is that byte,
/// every other `%` stays.
pub fn unquote_to_bytes(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        let byte = text[index];
        if byte == b'%'
            && index + 2 < text.len()
            && let (Some(high), Some(low)) =
                (hex_value(text[index + 1]), hex_value(text[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(byte);
        index += 1;
    }
    out
}

/// `bytes.decode("utf-8", "replace")`: every maximal invalid subsequence is one U+FFFD,
/// which is the rule of Python's decoder and of `String::from_utf8_lossy`.
pub fn decode_utf8_replace(data: &[u8]) -> String {
    String::from_utf8_lossy(data).into_owned()
}

/// `bytes.decode("latin-1")`.
pub fn decode_latin1(data: &[u8]) -> String {
    data.iter().map(|&byte| char::from(byte)).collect()
}

/// `urllib.parse.unquote(text)` with UTF-8 and `errors="replace"`.
///
/// Python decodes each run of ASCII characters with `unquote_to_bytes` and keeps every
/// other character as it is.
pub fn unquote(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut run_start: Option<usize> = None;
    for (position, c) in text.char_indices() {
        if c.is_ascii() {
            run_start.get_or_insert(position);
        } else {
            if let Some(start) = run_start.take() {
                out.push_str(&decode_utf8_replace(&unquote_to_bytes(
                    &text.as_bytes()[start..position],
                )));
            }
            out.push(c);
        }
    }
    if let Some(start) = run_start {
        out.push_str(&decode_utf8_replace(&unquote_to_bytes(
            &text.as_bytes()[start..],
        )));
    }
    out
}

/// `urllib.parse.quote(text, safe)` with UTF-8: letters, digits, `_.-~` and the
/// characters of `safe` stay, every other byte is `%XX` in upper case.
pub fn quote(text: &str, safe: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &byte in text.as_bytes() {
        let c = char::from(byte);
        if byte.is_ascii_alphanumeric()
            || b"_.-~".contains(&byte)
            || (byte < 0x80 && safe.contains(c))
        {
            out.push(c);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `urllib.parse.unquote_plus(text)`: `+` is a space, then `unquote`.
pub fn unquote_plus(text: &str) -> String {
    unquote(&text.replace('+', " "))
}

/// `urllib.parse.parse_qsl(text, keep_blank_values=True)` of Python 3.13 as Starlette's
/// `QueryParams` calls it: the pairs split at `&`, a pair without `=` has an empty value,
/// empty pairs are skipped, names and values are `unquote_plus`.
pub fn parse_qsl(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for field in text.split('&') {
        if field.is_empty() {
            continue;
        }
        let (name, value) = match field.find('=') {
            Some(equals) => (&field[..equals], &field[equals + 1..]),
            None => (field, ""),
        };
        pairs.push((unquote_plus(name), unquote_plus(value)));
    }
    pairs
}
