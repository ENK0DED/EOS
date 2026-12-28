//! `urllib.parse.urlsplit` of CPython 3.13.13 (`Lib/urllib/parse.py`) for a str, with the
//! properties `username`, `password`, `hostname` and `port` of its `SplitResult`.
//!
//! `urlsplit(url)` is ported with its default arguments (`scheme=''`,
//! `allow_fragments=True`), the only call of this crate. `_checknetloc` normalizes the
//! netloc with NFKC; the port keeps the characters whose NFKC form holds one of `/?#@:`
//! ([`NFKC_DELIMITER_CHARACTERS`], Unicode 15.1 of Python 3.13), which decide its outcome:
//! the five delimiters are no starters of a composition, so they are in the NFKC form of
//! the netloc exactly where they are in the NFKC form of one of its characters.

use eos_time::pystr;

use crate::ipaddress::{Address, ip_address};

/// The characters other than `/?#@:` whose NFKC form holds one of them
/// (`unicodedata.normalize('NFKC', c)`, Unicode 15.1), in order.
pub const NFKC_DELIMITER_CHARACTERS: [char; 19] = [
    '\u{2047}', '\u{2048}', '\u{2049}', '\u{2100}', '\u{2101}', '\u{2105}', '\u{2106}', '\u{2A74}',
    '\u{FE13}', '\u{FE16}', '\u{FE55}', '\u{FE56}', '\u{FE5F}', '\u{FE6B}', '\u{FF03}', '\u{FF0F}',
    '\u{FF1A}', '\u{FF1F}', '\u{FF20}',
];

/// `scheme_chars`.
fn is_scheme_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')
}

/// A `SplitResult`: the five parts of a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitResult {
    /// `scheme`, lower case.
    pub scheme: String,
    /// `netloc`.
    pub netloc: String,
    /// `path`.
    pub path: String,
    /// `query`.
    pub query: String,
    /// `fragment`.
    pub fragment: String,
}

/// `str.partition(separator)`: the text before, whether the separator was found, the text
/// after.
fn partition(text: &str, separator: char) -> (&str, bool, &str) {
    match text.split_once(separator) {
        Some((before, after)) => (before, true, after),
        None => (text, false, ""),
    }
}

/// `str.rpartition(separator)`.
fn rpartition(text: &str, separator: char) -> (&str, bool, &str) {
    match text.rsplit_once(separator) {
        Some((before, after)) => (before, true, after),
        None => ("", false, text),
    }
}

impl SplitResult {
    /// `_userinfo`: user name and password before the last `@` of the netloc.
    fn userinfo(&self) -> (Option<&str>, Option<&str>) {
        let (userinfo, have_info, _) = rpartition(&self.netloc, '@');
        if !have_info {
            return (None, None);
        }
        let (username, have_password, password) = partition(userinfo, ':');
        (Some(username), have_password.then_some(password))
    }

    /// `_hostinfo`: host name and port after the last `@`, a host in brackets without them.
    fn hostinfo(&self) -> (&str, Option<&str>) {
        let (_, _, hostinfo) = rpartition(&self.netloc, '@');
        let (_, have_open_br, bracketed) = partition(hostinfo, '[');
        let (hostname, port) = if have_open_br {
            let (hostname, _, rest) = partition(bracketed, ']');
            let (_, _, port) = partition(rest, ':');
            (hostname, port)
        } else {
            let (hostname, _, port) = partition(hostinfo, ':');
            (hostname, port)
        };
        (hostname, (!port.is_empty()).then_some(port))
    }

    /// `username`.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.userinfo().0
    }

    /// `password`.
    #[must_use]
    pub fn password(&self) -> Option<&str> {
        self.userinfo().1
    }

    /// `hostname`: lower case (`str.lower`) up to a `%`, the zone after it as given; `None`
    /// for an empty host.
    #[must_use]
    pub fn hostname(&self) -> Option<String> {
        let (hostname, _) = self.hostinfo();
        if hostname.is_empty() {
            return None;
        }
        let (host, percent, zone) = partition(hostname, '%');
        let mut out = pystr::lower(host);
        if percent {
            out.push('%');
            out.push_str(zone);
        }
        Some(out)
    }

    /// `port`.
    ///
    /// # Errors
    ///
    /// `ValueError`'s message for a port that is not ASCII digits
    /// (`Port could not be cast to integer value as '...'`), of `int()` beyond 4300
    /// digits (also leading zeros), or beyond 65535.
    pub fn port(&self) -> Result<Option<u32>, String> {
        let (_, port) = self.hostinfo();
        let Some(port) = port else {
            return Ok(None);
        };
        // `port.isdigit() and port.isascii()`: ASCII digits.
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!(
                "Port could not be cast to integer value as {}",
                pystr::repr(port)
            ));
        }
        // `int(port)`: Python's limit of 4300 digits applies before the range check.
        let value = pystr::int(port).map_err(|error| error.message)?;
        match value.to_i128().and_then(|value| u32::try_from(value).ok()) {
            Some(value) if value <= 65535 => Ok(Some(value)),
            _ => Err("Port out of range 0-65535".to_owned()),
        }
    }
}

/// `_splitnetloc(url, 2)`: the netloc up to the first of `/?#`, and the rest.
fn split_netloc(url: &str) -> (&str, &str) {
    let rest = &url[2..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest.split_at(end)
}

/// `_check_bracketed_host(hostname)`.
fn check_bracketed_host(hostname: &str) -> Result<(), String> {
    if let Some(rest) = hostname.strip_prefix('v') {
        // `re.match(r"\Av[a-fA-F0-9]+\..+\Z", hostname)`; `.` matches all but `\n`, which
        // `urlsplit` removed.
        let hex = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
        let valid = hex > 0
            && rest[hex..]
                .strip_prefix('.')
                .is_some_and(|tail| !tail.is_empty() && !tail.contains('\n'));
        if !valid {
            return Err("IPvFuture address is invalid".to_owned());
        }
        return Ok(());
    }
    match ip_address(hostname)? {
        Address::V4(_) => Err("An IPv4 address cannot be in brackets".to_owned()),
        Address::V6(..) => Ok(()),
    }
}

/// `_check_bracketed_netloc(netloc)`.
fn check_bracketed_netloc(netloc: &str) -> Result<(), String> {
    let (_, _, hostname_and_port) = rpartition(netloc, '@');
    let (before_bracket, have_open_br, bracketed) = partition(hostname_and_port, '[');
    let hostname = if have_open_br {
        if !before_bracket.is_empty() {
            return Err("Invalid IPv6 URL".to_owned());
        }
        let (hostname, _, port) = partition(bracketed, ']');
        if !port.is_empty() && !port.starts_with(':') {
            return Err("Invalid IPv6 URL".to_owned());
        }
        hostname
    } else {
        partition(hostname_and_port, ':').0
    };
    check_bracketed_host(hostname)
}

/// `_checknetloc(netloc)`.
fn check_netloc(netloc: &str) -> Result<(), String> {
    if netloc.is_ascii() {
        return Ok(());
    }
    // `@ : # ?` are removed before the normalization: only characters that become one of
    // `/?#@:` count, see the module.
    if netloc
        .chars()
        .any(|c| NFKC_DELIMITER_CHARACTERS.contains(&c))
    {
        return Err(format!(
            "netloc '{netloc}' contains invalid characters under NFKC normalization"
        ));
    }
    Ok(())
}

/// `urlsplit(url)`.
///
/// # Errors
///
/// `ValueError`'s message: `Invalid IPv6 URL`, those of the host in brackets, of
/// `ip_address` and of `_checknetloc`.
pub fn urlsplit(url: &str) -> Result<SplitResult, String> {
    // `url.lstrip(_WHATWG_C0_CONTROL_OR_SPACE)`, then `\t`, `\r`, `\n` removed.
    let url: String = url
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut scheme = String::new();
    let mut rest = url.as_str();
    if let Some(colon) = rest.find(':') {
        let candidate = &rest[..colon];
        let starts_with_letter = candidate
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic());
        if colon > 0 && starts_with_letter && candidate.chars().all(is_scheme_char) {
            scheme = candidate.to_ascii_lowercase();
            rest = &rest[colon + 1..];
        }
    }
    let mut netloc = "";
    if rest.starts_with("//") {
        let (found, after) = split_netloc(rest);
        netloc = found;
        rest = after;
        let open = netloc.contains('[');
        let close = netloc.contains(']');
        if open != close {
            return Err("Invalid IPv6 URL".to_owned());
        }
        if open && close {
            check_bracketed_netloc(netloc)?;
        }
    }
    let (rest, fragment) = match rest.split_once('#') {
        Some((before, after)) => (before, after),
        None => (rest, ""),
    };
    let (path, query) = match rest.split_once('?') {
        Some((before, after)) => (before, after),
        None => (rest, ""),
    };
    check_netloc(netloc)?;
    Ok(SplitResult {
        scheme,
        netloc: netloc.to_owned(),
        path: path.to_owned(),
        query: query.to_owned(),
        fragment: fragment.to_owned(),
    })
}
