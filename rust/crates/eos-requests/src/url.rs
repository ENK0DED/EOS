//! URLs as `requests` builds them: `parse_url` of urllib3 2.8.0 (`urllib3/util/url.py`),
//! `urlsplit`, `urlunparse`, `quote`, `quote_plus` and `unquote` of CPython 3.13
//! (`urllib/parse.py`), and `requote_uri` of requests (`requests/utils.py`).
//!
//! Strings are Rust strings: a lone surrogate, which a Python `str` can hold, cannot be
//! passed. A host that is not ASCII goes to the `idna` package in the reference
//! (UTS 46); the port refuses it with the typed error `Unported`.

use std::sync::LazyLock;

use regex::Regex;

use crate::error::{Class, Error, Result};

/// `urllib3.util.url.Url`: the parts of a URL after `parse_url`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Url {
    /// `scheme`, lower case.
    pub scheme: Option<String>,
    /// `auth`: the user information before `@`.
    pub auth: Option<String>,
    /// `host`, normalized for `http`, `https` and no scheme.
    pub host: Option<String>,
    /// `port`.
    pub port: Option<u16>,
    /// `path`.
    pub path: Option<String>,
    /// `query`.
    pub query: Option<String>,
    /// `fragment`.
    pub fragment: Option<String>,
}

impl Url {
    /// `Url.url`: the parts written back.
    #[must_use]
    pub fn url(&self) -> String {
        let mut url = String::new();
        if let Some(scheme) = &self.scheme {
            url.push_str(scheme);
            url.push_str("://");
        }
        if let Some(auth) = &self.auth {
            url.push_str(auth);
            url.push('@');
        }
        if let Some(host) = &self.host {
            url.push_str(host);
        }
        if let Some(port) = self.port {
            url.push(':');
            url.push_str(&port.to_string());
        }
        if let Some(path) = &self.path {
            url.push_str(path);
        }
        if let Some(query) = &self.query {
            url.push('?');
            url.push_str(query);
        }
        if let Some(fragment) = &self.fragment {
            url.push('#');
            url.push_str(fragment);
        }
        url
    }
}

/// `LocationParseError(location)`: its text is `Failed to parse: <location>`.
fn location_parse_error(location: &str) -> Error {
    Error::new(Class::ValueError, format!("Failed to parse: {location}"))
}

const IPV4_PAT: &str = r"(?:[0-9]{1,3}\.){3}[0-9]{1,3}";
const HEX_PAT: &str = "[0-9A-Fa-f]{1,4}";
const UNRESERVED_PAT: &str = r"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._\-~";

fn ipv6_pat() -> String {
    let ls32 = format!("(?:{HEX_PAT}:{HEX_PAT}|{IPV4_PAT})");
    let h = HEX_PAT;
    let variations = [
        format!("(?:{h}:){{6}}{ls32}"),
        format!("::(?:{h}:){{5}}{ls32}"),
        format!("(?:{h})?::(?:{h}:){{4}}{ls32}"),
        format!("(?:(?:{h}:)?{h})?::(?:{h}:){{3}}{ls32}"),
        format!("(?:(?:{h}:){{0,2}}{h})?::(?:{h}:){{2}}{ls32}"),
        format!("(?:(?:{h}:){{0,3}}{h})?::{h}:{ls32}"),
        format!("(?:(?:{h}:){{0,4}}{h})?::{ls32}"),
        format!("(?:(?:{h}:){{0,5}}{h})?::{h}"),
        format!("(?:(?:{h}:){{0,6}}{h})?::"),
    ];
    format!("(?:{})", variations.join("|"))
}

fn zone_id_pat() -> String {
    format!("(?:%25|%)(?:[{UNRESERVED_PAT}]|%[a-fA-F0-9]{{2}})+")
}

fn ipv6_addrz_pat() -> String {
    format!(r"\[{}(?:{})?\]", ipv6_pat(), zone_id_pat())
}

struct Patterns {
    uri: Regex,
    host_port: Regex,
    ipv6_addrz: Regex,
    zone_id: Regex,
    ipv4: Regex,
    target: Regex,
}

/// The patterns of `urllib3/util/url.py`, anchored as the module uses them (`match`
/// at the start, `fullmatch`, `search` with `$`). They hold no construct whose meaning
/// differs between Python's `re` and the `regex` crate: classes of literal characters,
/// alternatives and counted repetition, which both match leftmost-first.
static PATTERNS: LazyLock<Option<Patterns>> = LazyLock::new(|| {
    let reg_name = r"(?:[^\[\]%:/?#]|%[a-fA-F0-9]{2})*";
    Some(Patterns {
        uri: Regex::new(
            r"(?s)^(?:([a-zA-Z][a-zA-Z0-9+.-]*):)?(?://([^\\/?#]*))?([^?#]*)(?:\?([^#]*))?(?:#(.*))?$",
        )
        .ok()?,
        host_port: Regex::new(&format!(
            "(?s)^(?:({reg_name}|{IPV4_PAT}|{})(?::0*?(|0|[1-9][0-9]{{0,4}}))?)$",
            ipv6_addrz_pat()
        ))
        .ok()?,
        ipv6_addrz: Regex::new(&format!("^{}", ipv6_addrz_pat())).ok()?,
        zone_id: Regex::new(&format!(r"({})\]$", zone_id_pat())).ok()?,
        ipv4: Regex::new(r"^(?:0[xX][0-9a-fA-F]+|[0-9]+)(?:\.(?:0[xX][0-9a-fA-F]+|[0-9]+)){0,3}$")
            .ok()?,
        target: Regex::new(r"(?s)^(/[^?#]*)(?:\?([^#]*))?(?:#.*)?$").ok()?,
    })
});

fn patterns() -> Result<&'static Patterns> {
    PATTERNS
        .as_ref()
        .ok_or_else(|| Error::unported("the URL patterns of urllib3 did not compile"))
}

fn is_unreserved(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '~')
}

fn is_sub_delim(c: char) -> bool {
    matches!(
        c,
        '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+' | ',' | ';' | '='
    )
}

/// The character sets of urllib3's `_encode_invalid_chars`.
#[derive(Clone, Copy)]
enum Allowed {
    Userinfo,
    Path,
    Query,
    Unreserved,
}

impl Allowed {
    fn contains(self, c: char) -> bool {
        let userinfo = is_unreserved(c) || is_sub_delim(c) || c == ':';
        match self {
            Self::Unreserved => is_unreserved(c),
            Self::Userinfo => userinfo,
            Self::Path => userinfo || c == '@' || c == '/',
            Self::Query => userinfo || c == '@' || c == '/' || c == '?',
        }
    }
}

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// Upper-cases every `%hh` (`_PERCENT_RE.subn(lambda m: m.group(0).upper(), ...)`) and
/// counts them.
fn upper_percent(component: &str) -> (String, usize) {
    let bytes = component.as_bytes();
    let mut out = String::with_capacity(component.len());
    let mut count = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && is_hex(bytes[index + 1])
            && is_hex(bytes[index + 2])
        {
            out.push('%');
            out.push(char::from(bytes[index + 1].to_ascii_uppercase()));
            out.push(char::from(bytes[index + 2].to_ascii_uppercase()));
            count += 1;
            index += 3;
        } else {
            // A `%` or a character of a multi-byte sequence: copied as it is.
            let c = component[index..].chars().next().unwrap_or('\0');
            out.push(c);
            index += c.len_utf8();
        }
    }
    (out, count)
}

/// `_encode_invalid_chars(component, allowed_chars)`.
fn encode_invalid_chars(component: &str, allowed: Allowed) -> String {
    if !component.contains('%')
        && component.is_ascii()
        && component.chars().all(|c| allowed.contains(c))
    {
        return component.to_owned();
    }
    let (component, percent_encodings) = upper_percent(component);
    let bytes = component.as_bytes();
    let is_percent_encoded = percent_encodings == bytes.iter().filter(|&&b| b == b'%').count();
    let mut out = String::with_capacity(bytes.len());
    for &byte in bytes {
        if (is_percent_encoded && byte == b'%')
            || (byte < 128 && allowed.contains(char::from(byte)))
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `_remove_path_dot_segments(path)`.
fn remove_path_dot_segments(path: &str) -> String {
    let mut output: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        if segment == "." {
            continue;
        }
        if segment != ".." {
            output.push(segment);
        } else {
            output.pop();
        }
    }
    if path.starts_with('/') && output.first().is_none_or(|first| !first.is_empty()) {
        output.insert(0, "");
    }
    if path.ends_with("/.") || path.ends_with("/..") {
        output.push("");
    }
    output.join("/")
}

/// `chr(int(octet, 16))` of a `%hh` of a host, refused as a control character.
fn decode_percent_octet(octet: &str, error_host: &str) -> Result<char> {
    let value = u32::from_str_radix(&octet[1..], 16).unwrap_or(0);
    let decoded = char::from_u32(value).unwrap_or('\0');
    if decoded < '\x20' || decoded == '\x7f' {
        return Err(location_parse_error(&format!(
            "Host {} contains invalid percent-encoded control character {}",
            repr(error_host),
            repr(octet)
        )));
    }
    Ok(decoded)
}

fn repr(text: &str) -> String {
    eos_time::pystr::repr(text)
}

/// `_HOST_INVALID_CHAR_RE.search(host)`: the first of `\x00`-`\x20` and `\x7f`.
fn invalid_host_char(host: &str) -> Option<char> {
    host.chars().find(|&c| c <= '\x20' || c == '\x7f')
}

/// `_normalize_host(host, scheme)` of `urllib3/util/url.py`.
fn normalize_host(host: &str, scheme: Option<&str>) -> Result<String> {
    if host.is_empty() {
        return Ok(host.to_owned());
    }
    if let Some(c) = invalid_host_char(host) {
        return Err(location_parse_error(&format!(
            "Host {} contains invalid character {}",
            repr(host),
            repr(&c.to_string())
        )));
    }
    if !matches!(scheme, None | Some("http" | "https")) {
        return Ok(host.to_owned());
    }
    let p = patterns()?;
    if p.ipv6_addrz.is_match(host) {
        if let Some(found) = p.zone_id.captures(host).and_then(|c| c.get(1)) {
            let (start, end) = (found.start(), found.end());
            let zone = &host[start..end];
            let zone = if zone.starts_with("%25") && zone != "%25" {
                &zone[3..]
            } else {
                &zone[1..]
            };
            // `_PERCENT_RE.sub(_normalize_zone_id_percent_encoding, zone)`.
            let bytes = zone.as_bytes();
            let mut index = 0;
            while index + 2 < bytes.len() {
                if bytes[index] == b'%' && is_hex(bytes[index + 1]) && is_hex(bytes[index + 2]) {
                    decode_percent_octet(&zone[index..index + 3], host)?;
                    index += 3;
                } else {
                    index += 1;
                }
            }
            let (zone, _) = upper_percent(zone);
            let zone = encode_invalid_chars(&zone, Allowed::Unreserved);
            return Ok(format!(
                "{}%{zone}{}",
                host[..start].to_lowercase(),
                &host[end..]
            ));
        }
        return Ok(host.to_lowercase());
    }
    if p.ipv4.is_match(host) {
        return Ok(host.to_owned());
    }
    let mut host = host.to_owned();
    if host.contains('%') {
        // `_HOST_PERCENT_RE.sub(_normalize_host_percent_encoding, host)`.
        let bytes = host.as_bytes();
        let mut out = String::with_capacity(host.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'%' {
                if index + 2 < bytes.len() && is_hex(bytes[index + 1]) && is_hex(bytes[index + 2]) {
                    let octet = &host[index..index + 3];
                    let decoded = decode_percent_octet(octet, &host)?;
                    if is_unreserved(decoded) {
                        out.push(decoded);
                    } else {
                        out.push_str(&octet.to_ascii_uppercase());
                    }
                    index += 3;
                } else {
                    return Err(location_parse_error(&format!(
                        "{} is not a valid host",
                        repr(&host)
                    )));
                }
            } else {
                let c = host[index..].chars().next().unwrap_or('\0');
                out.push(c);
                index += c.len_utf8();
            }
        }
        host = out;
    }
    let mut labels = Vec::new();
    for label in host.split('.') {
        if !label.is_ascii() {
            return Err(Error::unported(format!(
                "the IDNA encoding of the host label {} (the idna package) is not ported",
                repr(label)
            )));
        }
        let (label, _) = upper_percent(&label.to_ascii_lowercase());
        labels.push(label);
    }
    Ok(labels.join("."))
}

/// `parse_url(url)` of urllib3 2.8.0.
///
/// # Errors
///
/// `LocationParseError` (class `ValueError` here; `requests` turns it into
/// `InvalidURL` with the same text): a host or port that does not parse, an invalid
/// character in the host, a port above 65535. `Unported` for a host that is not ASCII.
pub fn parse_url(url: &str) -> Result<Url> {
    if url.is_empty() {
        return Ok(Url::default());
    }
    let p = patterns()?;
    let source;
    let url = if scheme_prefix(url) {
        url
    } else {
        source = format!("//{url}");
        source.as_str()
    };
    let Some(captures) = p.uri.captures(url) else {
        return Err(Error::unported("the URL pattern of urllib3 always matches"));
    };
    let group = |i: usize| captures.get(i).map(|m| m.as_str().to_owned());
    let mut scheme = group(1);
    let authority = group(2);
    let mut path = group(3);
    let mut query = group(4);
    let mut fragment = group(5);
    let normalize_uri = scheme
        .as_deref()
        .is_none_or(|s| matches!(s.to_ascii_lowercase().as_str(), "http" | "https"));
    if let Some(s) = scheme.as_mut() {
        s.make_ascii_lowercase();
    }
    let (mut auth, mut host, mut port) = (None, None, None);
    if let Some(authority) = authority.filter(|a| !a.is_empty()) {
        let (auth_part, host_port) = match authority.rfind('@') {
            Some(at) => (&authority[..at], &authority[at + 1..]),
            None => ("", authority.as_str()),
        };
        auth = (!auth_part.is_empty()).then(|| auth_part.to_owned());
        let Some(found) = p.host_port.captures(host_port) else {
            if let Some(c) = invalid_host_char(host_port) {
                return Err(location_parse_error(&format!(
                    "Host {} contains invalid character {}",
                    repr(host_port),
                    repr(&c.to_string())
                )));
            }
            return Err(location_parse_error(&format!(
                "{} is not a valid host or port",
                repr(host_port)
            )));
        };
        host = found.get(1).map(|m| m.as_str().to_owned());
        port = found
            .get(2)
            .map(|m| m.as_str().to_owned())
            .filter(|p| !p.is_empty());
        if let Some(a) = auth.as_ref().filter(|_| normalize_uri) {
            auth = Some(encode_invalid_chars(a, Allowed::Userinfo));
        }
    }
    let port = match port {
        Some(digits) => match digits.parse::<u32>() {
            Ok(value) if value <= 65535 => Some(u16::try_from(value).unwrap_or(0)),
            _ => return Err(location_parse_error(url)),
        },
        None => None,
    };
    let host = match host {
        Some(h) => Some(normalize_host(&h, scheme.as_deref())?),
        None => None,
    };
    if normalize_uri {
        if let Some(p) = path.as_deref().filter(|p| !p.is_empty()) {
            path = Some(encode_invalid_chars(
                &remove_path_dot_segments(p),
                Allowed::Path,
            ));
        }
        if let Some(q) = query.as_deref().filter(|q| !q.is_empty()) {
            query = Some(encode_invalid_chars(q, Allowed::Query));
        }
        if let Some(f) = fragment.as_deref().filter(|f| !f.is_empty()) {
            fragment = Some(encode_invalid_chars(f, Allowed::Query));
        }
    }
    if path.as_deref().is_none_or(str::is_empty) {
        path = if query.is_some() || fragment.is_some() {
            Some(String::new())
        } else {
            None
        };
    }
    // `Url.__new__` puts a `/` before a path that has none.
    if let Some(p) = path
        .as_ref()
        .filter(|p| !p.is_empty() && !p.starts_with('/'))
    {
        path = Some(format!("/{p}"));
    }
    Ok(Url {
        scheme,
        auth,
        host,
        port,
        path,
        query,
        fragment,
    })
}

/// `_SCHEME_RE.search(url)`: `^(?:[a-zA-Z][a-zA-Z0-9+-]*:|/)`.
fn scheme_prefix(url: &str) -> bool {
    let bytes = url.as_bytes();
    if bytes.first() == Some(&b'/') {
        return true;
    }
    if !bytes.first().is_some_and(u8::is_ascii_alphabetic) {
        return false;
    }
    for &b in &bytes[1..] {
        if b == b':' {
            return true;
        }
        if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'-') {
            return false;
        }
    }
    false
}

/// `_encode_target(target)` of urllib3: the target of the request line.
///
/// # Errors
///
/// `LocationParseError` for a target that does not start with `/`.
pub fn encode_target(target: &str) -> Result<String> {
    let p = patterns()?;
    let Some(found) = p.target.captures(target) else {
        return Err(location_parse_error(&format!(
            "{} is not a valid request URI",
            repr(target)
        )));
    };
    let path = found.get(1).map_or("", |m| m.as_str());
    let mut encoded = encode_invalid_chars(path, Allowed::Path);
    if let Some(query) = found.get(2) {
        encoded.push('?');
        encoded.push_str(&encode_invalid_chars(query.as_str(), Allowed::Query));
    }
    Ok(encoded)
}

/// `urllib.parse.SplitResult` of `urlsplit(url)` (CPython 3.13).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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

/// `_WHATWG_C0_CONTROL_OR_SPACE`: `\x00` to `\x20`.
fn is_c0_control_or_space(c: char) -> bool {
    c <= ' '
}

/// `urlsplit(url)`.
///
/// # Errors
///
/// `ValueError("Invalid IPv6 URL")` for unbalanced brackets in the netloc; `Unported`
/// for a netloc that is not ASCII (CPython checks its NFKC normalization) or holds
/// brackets (CPython checks the address inside).
pub fn urlsplit(url: &str) -> Result<SplitResult> {
    let url = url.trim_start_matches(is_c0_control_or_space);
    let mut url: String = url
        .chars()
        .filter(|&c| !matches!(c, '\t' | '\r' | '\n'))
        .collect();
    let mut result = SplitResult::default();
    if let Some(i) = url.find(':') {
        let first = url.chars().next().unwrap_or('\0');
        if i > 0
            && first.is_ascii_alphabetic()
            && url[..i]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        {
            result.scheme = url[..i].to_ascii_lowercase();
            url = url[i + 1..].to_owned();
        }
    }
    if url.starts_with("//") {
        let delim = url[2..].find(['/', '?', '#']).map_or(url.len(), |d| d + 2);
        result.netloc = url[2..delim].to_owned();
        url = url[delim..].to_owned();
        let open = result.netloc.contains('[');
        let close = result.netloc.contains(']');
        if open != close {
            return Err(Error::new(Class::ValueError, "Invalid IPv6 URL"));
        }
        if open {
            return Err(Error::unported(
                "a bracketed netloc in urlsplit is not ported",
            ));
        }
    }
    if let Some(hash) = url.find('#') {
        result.fragment = url[hash + 1..].to_owned();
        url.truncate(hash);
    }
    if let Some(question) = url.find('?') {
        result.query = url[question + 1..].to_owned();
        url.truncate(question);
    }
    if !result.netloc.is_ascii() {
        return Err(Error::unported(
            "the NFKC check of a netloc that is not ASCII is not ported",
        ));
    }
    result.path = url;
    Ok(result)
}

impl SplitResult {
    /// The user information of the netloc (`_userinfo`): username and password.
    fn userinfo(&self) -> (Option<&str>, Option<&str>) {
        let Some(at) = self.netloc.rfind('@') else {
            return (None, None);
        };
        let userinfo = &self.netloc[..at];
        match userinfo.find(':') {
            Some(colon) => (Some(&userinfo[..colon]), Some(&userinfo[colon + 1..])),
            None => (Some(userinfo), None),
        }
    }

    /// `.username`.
    #[must_use]
    pub fn username(&self) -> Option<&str> {
        self.userinfo().0
    }

    /// `.password`.
    #[must_use]
    pub fn password(&self) -> Option<&str> {
        self.userinfo().1
    }

    /// The host and port text of the netloc (`_hostinfo`), for a netloc without brackets.
    fn hostinfo(&self) -> (&str, Option<&str>) {
        let hostinfo = self
            .netloc
            .rfind('@')
            .map_or(self.netloc.as_str(), |at| &self.netloc[at + 1..]);
        match hostinfo.find(':') {
            Some(colon) => (&hostinfo[..colon], Some(&hostinfo[colon + 1..])),
            None => (hostinfo, None),
        }
    }

    /// `.hostname`: lower case, `None` when empty.
    #[must_use]
    pub fn hostname(&self) -> Option<String> {
        let (host, _) = self.hostinfo();
        (!host.is_empty()).then(|| eos_time::pystr::lower(host))
    }

    /// `.port`.
    ///
    /// # Errors
    ///
    /// `ValueError` of a port that is no number (`Port could not be cast to integer
    /// value as '<port>'`) or out of range (`Port out of range 0-65535`).
    pub fn port(&self) -> Result<Option<u16>> {
        let (_, port) = self.hostinfo();
        let Some(port) = port.filter(|p| !p.is_empty()) else {
            return Ok(None);
        };
        if !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::new(
                Class::ValueError,
                format!("Port could not be cast to integer value as {}", repr(port)),
            ));
        }
        match port.trim_start_matches('0').parse::<u32>() {
            Ok(value) if value <= 65535 => Ok(Some(u16::try_from(value).unwrap_or(0))),
            Err(_) if port.trim_start_matches('0').is_empty() => Ok(Some(0)),
            _ => Err(Error::new(Class::ValueError, "Port out of range 0-65535")),
        }
    }
}

/// `urlunparse((scheme, netloc, path, "", query, fragment))` of CPython 3.13.
#[must_use]
pub fn urlunparse(scheme: &str, netloc: &str, path: &str, query: &str, fragment: &str) -> String {
    let mut url = path.to_owned();
    if !netloc.is_empty() {
        if !url.is_empty() && !url.starts_with('/') {
            url.insert(0, '/');
        }
        url = format!("//{netloc}{url}");
    } else if url.starts_with("//")
        || (!scheme.is_empty()
            && USES_NETLOC.contains(&scheme)
            && (url.is_empty() || url.starts_with('/')))
    {
        url = format!("//{url}");
    }
    if !scheme.is_empty() {
        url = format!("{scheme}:{url}");
    }
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    if !fragment.is_empty() {
        url.push('#');
        url.push_str(fragment);
    }
    url
}

pub(crate) const USES_NETLOC: [&str; 26] = [
    "", "ftp", "http", "gopher", "nntp", "telnet", "imap", "wais", "file", "mms", "https", "shttp",
    "snews", "prospero", "rtsp", "rtsps", "rtspu", "rsync", "svn", "svn+ssh", "sftp", "nfs", "git",
    "git+ssh", "ws", "wss",
];

fn is_always_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'~')
}

/// `quote(text, safe)`: the UTF-8 bytes of `text`, each byte outside the letters,
/// digits, `_.-~` and the ASCII characters of `safe` as `%HH`.
#[must_use]
pub fn quote(text: &str, safe: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if is_always_safe(b) || (b.is_ascii() && safe.as_bytes().contains(&b)) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `quote_plus(text, safe="")`: `quote` with spaces as `+`.
#[must_use]
pub fn quote_plus(text: &str) -> String {
    if !text.contains(' ') {
        return quote(text, "");
    }
    quote(text, " ").replace(' ', "+")
}

/// `unquote(text)`: `%hh` decoded in the ASCII runs of `text`, as UTF-8 with
/// `errors="replace"`.
#[must_use]
pub fn unquote(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut run: Vec<u8> = Vec::new();
    let flush = |run: &mut Vec<u8>, out: &mut String| {
        if !run.is_empty() {
            out.push_str(&String::from_utf8_lossy(&unquote_to_bytes(run)));
            run.clear();
        }
    };
    for c in text.chars() {
        if c.is_ascii() {
            run.push(u8::try_from(u32::from(c)).unwrap_or(0));
        } else {
            flush(&mut run, &mut out);
            out.push(c);
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `unquote_to_bytes(ascii)`.
fn unquote_to_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && is_hex(bytes[index + 1])
            && is_hex(bytes[index + 2])
        {
            let hex = [bytes[index + 1], bytes[index + 2]];
            let text = std::str::from_utf8(&hex).unwrap_or("00");
            out.push(u8::from_str_radix(text, 16).unwrap_or(0));
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    out
}

/// `unquote_unreserved(uri)` of requests.
fn unquote_unreserved(uri: &str) -> Result<String> {
    let mut parts = uri.split('%');
    let mut out = parts.next().unwrap_or("").to_owned();
    for part in parts {
        let h: String = part.chars().take(2).collect();
        if h.chars().count() == 2 && !h.is_ascii() {
            return Err(Error::unported(format!(
                "a percent escape with the characters {} (str.isalnum and int(h, 16) beyond ASCII) is not ported",
                repr(&h)
            )));
        }
        if h.len() == 2 && h.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let Ok(value) = u8::from_str_radix(&h, 16) else {
                return Err(Error::new(
                    Class::InvalidUrl,
                    format!("Invalid percent-escape sequence: '{h}'"),
                ));
            };
            let c = char::from(value);
            if is_unreserved(c) {
                out.push(c);
                out.push_str(&part[2..]);
            } else {
                out.push('%');
                out.push_str(part);
            }
        } else {
            out.push('%');
            out.push_str(part);
        }
    }
    Ok(out)
}

/// `requote_uri(uri)` of requests: unreserved escapes decoded, then quoted with the
/// reserved, unreserved and `%` characters safe; with `%` unsafe after an escape that
/// is not one.
///
/// # Errors
///
/// `Unported` for a percent escape with characters beyond ASCII that Python takes for
/// letters or digits.
pub fn requote_uri(uri: &str) -> Result<String> {
    match unquote_unreserved(uri) {
        Ok(unquoted) => Ok(quote(&unquoted, "!#$%&'()*+,/:;=?@[]~")),
        Err(error) if error.class() == Class::InvalidUrl => Ok(quote(uri, "!#$&'()*+,/:;=?@[]~")),
        Err(error) => Err(error),
    }
}

const USES_PARAMS: [&str; 16] = [
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu",
    "sip", "sips", "mms", "sftp", "tel",
];

const USES_RELATIVE: [&str; 20] = [
    "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
    "prospero", "rtsp", "rtsps", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
];

/// `urllib.parse.ParseResult` of `urlparse(url)` (CPython 3.13).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParseResult {
    /// `scheme`.
    pub scheme: String,
    /// `netloc`.
    pub netloc: String,
    /// `path`.
    pub path: String,
    /// `params`: after `;` in the last segment of the path.
    pub params: String,
    /// `query`.
    pub query: String,
    /// `fragment`.
    pub fragment: String,
}

/// `urlparse(url, scheme)`: [`urlsplit`] with the default scheme and the `;params` of
/// the last path segment.
///
/// # Errors
///
/// The errors of [`urlsplit`].
pub fn urlparse(url: &str, default_scheme: &str) -> Result<ParseResult> {
    let split = urlsplit(url)?;
    let scheme = if split.scheme.is_empty() {
        default_scheme.to_owned()
    } else {
        split.scheme
    };
    let (path, params) = if USES_PARAMS.contains(&scheme.as_str()) && split.path.contains(';') {
        let i = match split.path.rfind('/') {
            Some(slash) => split.path[slash..].find(';').map(|i| i + slash),
            None => split.path.find(';'),
        };
        match i {
            Some(i) => (split.path[..i].to_owned(), split.path[i + 1..].to_owned()),
            None => (split.path.clone(), String::new()),
        }
    } else {
        (split.path.clone(), String::new())
    };
    Ok(ParseResult {
        scheme,
        netloc: split.netloc,
        path,
        params,
        query: split.query,
        fragment: split.fragment,
    })
}

impl ParseResult {
    /// `geturl()`: `urlunparse(self)`.
    #[must_use]
    pub fn geturl(&self) -> String {
        let path = if self.params.is_empty() {
            self.path.clone()
        } else {
            format!("{};{}", self.path, self.params)
        };
        urlunparse(
            &self.scheme,
            &self.netloc,
            &path,
            &self.query,
            &self.fragment,
        )
    }
}

/// `urljoin(base, url)` of CPython 3.13.
///
/// # Errors
///
/// The errors of [`urlsplit`] on either URL.
pub fn urljoin(base: &str, url: &str) -> Result<String> {
    if base.is_empty() {
        return Ok(url.to_owned());
    }
    if url.is_empty() {
        return Ok(base.to_owned());
    }
    let b = urlparse(base, "")?;
    let mut u = urlparse(url, &b.scheme)?;
    if u.scheme != b.scheme || !USES_RELATIVE.contains(&u.scheme.as_str()) {
        return Ok(url.to_owned());
    }
    if USES_NETLOC.contains(&u.scheme.as_str()) {
        if !u.netloc.is_empty() {
            return Ok(u.geturl());
        }
        u.netloc = b.netloc.clone();
    }
    if u.path.is_empty() && u.params.is_empty() {
        u.path = b.path.clone();
        u.params = b.params.clone();
        if u.query.is_empty() {
            u.query = b.query.clone();
        }
        return Ok(u.geturl());
    }
    let mut base_parts: Vec<&str> = b.path.split('/').collect();
    if base_parts.last().is_some_and(|last| !last.is_empty()) {
        base_parts.pop();
    }
    let segments: Vec<&str> = if u.path.starts_with('/') {
        u.path.split('/').collect()
    } else {
        let mut all = base_parts;
        all.extend(u.path.split('/'));
        if all.len() > 2 {
            let last = all.len() - 1;
            let middle: Vec<&str> = all[1..last]
                .iter()
                .copied()
                .filter(|s| !s.is_empty())
                .collect();
            let mut kept = vec![all[0]];
            kept.extend(middle);
            kept.push(all[last]);
            all = kept;
        }
        all
    };
    let mut resolved: Vec<&str> = Vec::new();
    for seg in &segments {
        match *seg {
            ".." => {
                resolved.pop();
            }
            "." => {}
            other => resolved.push(other),
        }
    }
    if segments
        .last()
        .is_some_and(|last| *last == "." || *last == "..")
    {
        resolved.push("");
    }
    let joined = resolved.join("/");
    u.path = if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    };
    Ok(u.geturl())
}
