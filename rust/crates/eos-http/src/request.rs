//! A request as a handler sees it: uvicorn's ASGI scope (path decoding, proxy headers)
//! and Starlette's `Request`, `URL`, `Headers` and `QueryParams` over it.

use crate::params::Arguments;
use crate::parse::Head;
use crate::pyurl::{self, SplitResult};

/// One request: the scope uvicorn builds and the body.
#[derive(Clone, Debug, Default)]
pub struct Request {
    /// `scope["method"]`.
    pub method: String,
    /// `scope["http_version"]`: `"1.1"`, `"1.0"`, `"0.9"` or `"2.0"`.
    pub http_version: String,
    /// `scope["scheme"]`: `http`, or the `x-forwarded-proto` of uvicorn's proxy headers.
    pub scheme: String,
    /// `scope["path"]`: the target's path, percent-decoded with UTF-8 and
    /// `errors="replace"` if it holds a `%`.
    pub path: String,
    /// `scope["raw_path"]`.
    pub raw_path: Vec<u8>,
    /// `scope["query_string"]`.
    pub query_string: Vec<u8>,
    /// `scope["headers"]`: names in lower case, in the order received.
    pub headers: Vec<(Vec<u8>, Vec<u8>)>,
    /// `scope["server"]`: the address the connection was accepted on.
    pub server: Option<(String, u16)>,
    /// `scope["client"]`: the peer, or the `x-forwarded-for` of the proxy headers.
    pub client: Option<(String, u16)>,
    /// The path parameters of the matched route, in the order of the path.
    pub path_params: Vec<(String, String)>,
    /// The body. Read only for a route that reads it (FastAPI reads the body only for an
    /// operation with a body parameter); empty for every other route.
    pub body: Vec<u8>,
    /// The validated arguments of the handler: [`crate::params::Signature::solve`] of the
    /// route's signature, solved before the handler runs.
    pub arguments: Arguments,
    /// Optional tighter server-side budget for a projected range response.
    /// Never populated from the client or allowed to raise a route limit.
    pub range_response_limit: Option<usize>,
}

/// `host` of a valid `Host` header, as `starlette._utils.ParsedHost`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHost {
    /// The host as sent, with brackets around an IP literal.
    pub host: String,
    /// The port digits, if any.
    pub port: Option<String>,
}

impl ParsedHost {
    /// `ParsedHost.authority`.
    pub fn authority(&self) -> String {
        match &self.port {
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        }
    }

    /// `ParsedHost.is_valid_port`: at most five digits after the leading zeros and at
    /// most 65535.
    pub fn is_valid_port(&self) -> bool {
        let Some(port) = &self.port else {
            return true;
        };
        let digits = port.trim_start_matches('0');
        digits.len() <= 5 && digits.parse::<u32>().unwrap_or(0) <= 65_535
    }
}

/// A character of `[a-z0-9._~%!$&'()*+,;=-]` under `re.IGNORECASE`.
fn is_host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "._~%!$&'()*+,;=-".contains(c)
}

/// `starlette._utils.parse_host_header`: `_HOST_RE.fullmatch` and the IPv6 check.
pub fn parse_host_header(header: &str) -> Option<ParsedHost> {
    let (host, rest) = if let Some(inner) = header.strip_prefix('[') {
        let close = inner.find(']')?;
        let literal = &inner[..close];
        let valid = if let Some(future) = literal.strip_prefix('v') {
            // `(?-i:v)[a-f0-9]+\.[a-z0-9._~!$&'()*+,;=:-]+`
            let dot = future.find('.')?;
            dot > 0
                && future[..dot].chars().all(|c| c.is_ascii_hexdigit())
                && future.len() > dot + 1
                && future[dot + 1..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._~!$&'()*+,;=:-".contains(c))
        } else {
            // `[a-f0-9]*:[a-f0-9.:]+`, then `ipaddress.IPv6Address`.
            let colon = literal.find(':')?;
            literal[..colon].chars().all(|c| c.is_ascii_hexdigit())
                && literal.len() > colon + 1
                && literal[colon + 1..]
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() || c == '.' || c == ':')
                && ipv6_address(literal)
        };
        if !valid {
            return None;
        }
        (&header[..close + 2], &header[close + 2..])
    } else {
        let end = header
            .find(|c: char| !is_host_char(c))
            .unwrap_or(header.len());
        if end == 0 {
            return None;
        }
        (&header[..end], &header[end..])
    };
    let port = if rest.is_empty() {
        None
    } else {
        let digits = rest.strip_prefix(':')?;
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        Some(digits.to_owned())
    };
    Some(ParsedHost {
        host: host.to_owned(),
        port,
    })
}

/// `int(text)` of Python for the port of a forwarded address, `None` where it raises.
/// The port is only shown in logs; a value beyond `u16` is kept as 0.
fn python_int(text: &str) -> Option<u16> {
    let text = eos_time::pystr::strip(text).replace('_', "");
    let digits = text.strip_prefix('+').unwrap_or(&text);
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse::<u16>().unwrap_or(0))
}

/// `uvicorn.middleware.proxy_headers._parse_host_port`.
fn parse_host_port(value: &str) -> (String, u16) {
    if let Some(inner) = value.strip_prefix('[') {
        let Some(close) = inner.find(']') else {
            return (value.to_owned(), 0);
        };
        let host = &inner[..close];
        let remainder = &inner[close + 1..];
        if remainder.is_empty() {
            return (host.to_owned(), 0);
        }
        let Some(port) = remainder.strip_prefix(':') else {
            return (value.to_owned(), 0);
        };
        return (host.to_owned(), python_int(port).unwrap_or(0));
    }
    if value.matches(':').count() == 1 {
        let colon = value.rfind(':').unwrap_or(0);
        return match python_int(&value[colon + 1..]) {
            Some(port) => (value[..colon].to_owned(), port),
            None => (value.to_owned(), 0),
        };
    }
    (value.to_owned(), 0)
}

/// `ipaddress.IPv6Address(text)` accepts it. Rust's parser takes the same forms for the
/// characters the pattern lets through (hex digits, `:` and `.`, no zone).
fn ipv6_address(text: &str) -> bool {
    text.parse::<std::net::Ipv6Addr>().is_ok()
}

impl Request {
    /// The scope uvicorn builds from a parsed head (`HttpToolsProtocol.on_headers_complete`)
    /// with the proxy headers of `ProxyHeadersMiddleware` (`forwarded_allow_ips="*"`).
    ///
    /// `path` is the parsed target's path: ASCII, decoded only if it holds a `%`.
    pub fn from_head(
        head: &Head,
        path: &[u8],
        query: &[u8],
        server: Option<(String, u16)>,
        client: Option<(String, u16)>,
    ) -> Self {
        let raw = pyurl::decode_latin1(path);
        let decoded = if raw.contains('%') {
            pyurl::unquote(&raw)
        } else {
            raw
        };
        let mut request = Self {
            method: head.method.clone(),
            http_version: head.http_version(),
            scheme: "http".to_owned(),
            path: decoded,
            raw_path: path.to_vec(),
            query_string: query.to_vec(),
            headers: head.headers.clone(),
            server,
            client,
            path_params: Vec::new(),
            body: Vec::new(),
            arguments: Arguments::default(),
            range_response_limit: None,
        };
        request.apply_proxy_headers();
        request
    }

    /// `uvicorn.middleware.proxy_headers.ProxyHeadersMiddleware` with every client trusted:
    /// the last `x-forwarded-proto` sets the scheme if it is `http`, `https`, `ws` or
    /// `wss` (stripped); the first entry of the `x-forwarded-for` values joined sets the
    /// client, with its port (`0` when it has none or it is no number).
    fn apply_proxy_headers(&mut self) {
        let last = |name: &[u8]| {
            self.headers
                .iter()
                .rev()
                .find(|(found, _)| found == name)
                .map(|(_, value)| pyurl::decode_latin1(value))
        };
        if let Some(proto) = last(b"x-forwarded-proto") {
            let proto = eos_time::pystr::strip(&proto).to_owned();
            if ["http", "https", "ws", "wss"].contains(&proto.as_str()) {
                self.scheme = proto;
            }
        }
        let forwarded: Vec<String> = self
            .headers
            .iter()
            .filter(|(name, _)| name == b"x-forwarded-for")
            .map(|(_, value)| pyurl::decode_latin1(value))
            .collect();
        if !forwarded.is_empty() {
            // `get_trusted_client_address` with `*`: the first entry of all values joined
            // with ", ", stripped, as `_parse_host_port` splits it.
            let joined = forwarded.join(", ");
            let first = joined.split(',').next().unwrap_or("");
            let (host, port) = parse_host_port(eos_time::pystr::strip(first));
            if !host.is_empty() {
                self.client = Some((host, port));
            }
        }
    }

    /// The first value of a header (Starlette's `Headers.get`), latin-1 decoded.
    pub fn header(&self, name: &str) -> Option<String> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(found, _)| found.as_slice() == name.as_bytes())
            .map(|(_, value)| pyurl::decode_latin1(value))
    }

    /// Every value of a header (`Headers.getlist`), latin-1 decoded.
    pub fn header_list(&self, name: &str) -> Vec<String> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .filter(|(found, _)| found.as_slice() == name.as_bytes())
            .map(|(_, value)| pyurl::decode_latin1(value))
            .collect()
    }

    /// `str(request.url)`: Starlette's `URL(scope=...)`.
    pub fn url(&self) -> String {
        let host = self.header("host");
        let parsed = host.as_deref().and_then(parse_host_header);
        let netloc = match parsed {
            Some(parsed) if parsed.is_valid_port() => Some(parsed.authority()),
            _ => self.server.as_ref().map(|(host, port)| {
                let host = if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    host.clone()
                };
                let default = match self.scheme.as_str() {
                    "https" | "wss" => 443,
                    _ => 80,
                };
                if *port == default {
                    host
                } else {
                    format!("{host}:{port}")
                }
            }),
        };
        let query = pyurl::decode_latin1(&self.query_string);
        match netloc {
            Some(netloc) => SplitResult {
                scheme: self.scheme.clone(),
                netloc,
                path: self.path.clone(),
                query,
                fragment: String::new(),
            }
            .geturl(),
            None if query.is_empty() => self.path.clone(),
            None => format!("{}?{query}", self.path),
        }
    }

    /// `request.url.components`: `urlsplit(str(request.url))`.
    pub fn url_parts(&self) -> SplitResult {
        // The netloc comes from a validated host or the server address: no error.
        pyurl::urlsplit(&self.url()).unwrap_or_default()
    }

    /// `request.url.path`, the `instance` of a problem document.
    pub fn url_path(&self) -> String {
        self.url_parts().path
    }

    /// `request.query_params` as pairs in their order: `parse_qsl(query_string.decode(
    /// "latin-1"), keep_blank_values=True)`.
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        pyurl::parse_qsl(&pyurl::decode_latin1(&self.query_string))
    }

    /// `request.query_params[name]` of Starlette's `ImmutableMultiDict`: the last value.
    pub fn query_param(&self, name: &str) -> Option<String> {
        self.query_pairs()
            .into_iter()
            .rev()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value)
    }

    /// `request.query_params.getlist(name)`.
    pub fn query_list(&self, name: &str) -> Vec<String> {
        self.query_pairs()
            .into_iter()
            .filter(|(found, _)| found == name)
            .map(|(_, value)| value)
            .collect()
    }

    /// `request.path_params[name]`.
    pub fn path_param(&self, name: &str) -> Option<&str> {
        self.path_params
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value.as_str())
    }
}
