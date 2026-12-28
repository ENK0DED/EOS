//! The request parser of the reference: llhttp (httptools 0.8.0, strict mode) as uvicorn
//! 0.58 calls it, and httptools' `parse_url`.
//!
//! The rules are those that `parity/rest/wire.py` measured on the reference server (each
//! probe there names one); what no probe measured follows the grammar of llhttp and is
//! named so in `rust/PORTING.md`. A request that llhttp refuses gets uvicorn's answer
//! `400 Invalid HTTP request received.` and the connection is closed (`wire`).
//!
//! The parser works on the bytes a connection has received so far. It answers
//! [`Parsed::Incomplete`] while what it has seen can still become a valid request, so that
//! an invalid byte is refused as soon as it arrives, as llhttp does. A connection finds
//! the end of a head with [`HeadScanner`], which looks at each received byte once, and
//! parses the head when it is complete.

/// The methods llhttp accepts in a request line (`METHODS_HTTP` of llhttp 9). `PRI` (the
/// preface of HTTP/2) is refused by the reference (probe "pri method") and is not here.
/// The methods of RTSP are refused (probe "rtsp method").
const METHODS: [&str; 35] = [
    "DELETE",
    "GET",
    "HEAD",
    "POST",
    "PUT",
    "CONNECT",
    "OPTIONS",
    "TRACE",
    "COPY",
    "LOCK",
    "MKCOL",
    "MOVE",
    "PROPFIND",
    "PROPPATCH",
    "SEARCH",
    "UNLOCK",
    "BIND",
    "REBIND",
    "UNBIND",
    "ACL",
    "REPORT",
    "MKACTIVITY",
    "CHECKOUT",
    "MERGE",
    "M-SEARCH",
    "NOTIFY",
    "SUBSCRIBE",
    "UNSUBSCRIBE",
    "PATCH",
    "PURGE",
    "MKCALENDAR",
    "LINK",
    "UNLINK",
    "SOURCE",
    "QUERY",
];

/// The most bytes of a request head the port reads. The reference has no bound (llhttp
/// without a header limit: probes "long header", "many headers"); the port refuses a
/// longer head as malformed, so that a client cannot fill the memory of the process.
pub const MAX_HEAD: usize = 8 << 20;

/// The longest request target. httptools' `parse_url` keeps offsets in 16 bits and
/// fails for a longer URL (probe "long path", 70 000 bytes).
pub const MAX_TARGET: usize = 65_535;

/// How the body of a request is framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// No body.
    None,
    /// `content-length` bytes.
    Length(u64),
    /// `transfer-encoding: chunked`.
    Chunked,
}

/// A request head as llhttp hands it to uvicorn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// The method, as sent (upper case).
    pub method: String,
    /// The request target, as sent.
    pub target: Vec<u8>,
    /// The HTTP version: `(1, 1)`, `(1, 0)`, `(0, 9)` (also a request line without a
    /// version) or `(2, 0)`.
    pub version: (u8, u8),
    /// The header fields in their order, names in lower case (uvicorn's `on_header`),
    /// values without leading white space.
    pub headers: Vec<(Vec<u8>, Vec<u8>)>,
    /// The framing of the body.
    pub framing: Framing,
    /// `connection` names `upgrade` and an `upgrade` field is present (llhttp's
    /// `should_upgrade`).
    pub upgrade: bool,
}

impl Head {
    /// uvicorn's `scope["http_version"]`.
    pub fn http_version(&self) -> String {
        format!("{}.{}", self.version.0, self.version.1)
    }

    /// `keep_alive` of uvicorn: not HTTP/1.0, and llhttp's `should_keep_alive`
    /// (HTTP/1.1 unless `connection: close`; other versions only with
    /// `connection: keep-alive`).
    pub fn keep_alive(&self) -> bool {
        if self.version == (1, 0) {
            return false;
        }
        let tokens = self.connection_tokens();
        if self.version.0 > 0 && self.version.1 > 0 {
            !tokens.iter().any(|token| token == b"close")
        } else {
            tokens.iter().any(|token| token == b"keep-alive")
        }
    }

    /// The tokens of every `connection` field, lower case.
    fn connection_tokens(&self) -> Vec<Vec<u8>> {
        let mut tokens = Vec::new();
        for (name, value) in &self.headers {
            if name == b"connection" {
                for token in value.split(|&byte| byte == b',') {
                    tokens.push(trim_ows(token).to_ascii_lowercase());
                }
            }
        }
        tokens
    }

    /// uvicorn's `expect_100_continue`: a field `expect: 100-continue` (any case).
    pub fn expect_continue(&self) -> bool {
        self.headers
            .iter()
            .any(|(name, value)| name == b"expect" && value.eq_ignore_ascii_case(b"100-continue"))
    }

    /// uvicorn's `_get_upgrade`: the `upgrade` value in lower case if the last
    /// `connection` field names `upgrade`.
    pub fn upgrade_protocol(&self) -> Option<Vec<u8>> {
        let mut connection: Vec<Vec<u8>> = Vec::new();
        let mut upgrade = None;
        for (name, value) in &self.headers {
            if name == b"connection" {
                connection = value
                    .split(|&byte| byte == b',')
                    .map(|token| python_strip(&token.to_ascii_lowercase()).to_vec())
                    .collect();
            }
            if name == b"upgrade" {
                upgrade = Some(value.to_ascii_lowercase());
            }
        }
        if connection.iter().any(|token| token == b"upgrade") {
            upgrade
        } else {
            None
        }
    }

    /// The first value of a field (names in lower case).
    pub fn header(&self, name: &[u8]) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(found, _)| found == name)
            .map(|(_, value)| value.as_slice())
    }
}

/// `bytes.strip()`: ASCII white space at both ends.
fn python_strip(data: &[u8]) -> &[u8] {
    let is_space = |byte: &u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = data
        .iter()
        .position(|byte| !is_space(byte))
        .unwrap_or(data.len());
    let end = data
        .iter()
        .rposition(|byte| !is_space(byte))
        .map_or(start, |end| end + 1);
    &data[start..end]
}

/// Space and tab at both ends.
fn trim_ows(data: &[u8]) -> &[u8] {
    let is_ows = |byte: &u8| matches!(byte, b' ' | b'\t');
    let start = data
        .iter()
        .position(|byte| !is_ows(byte))
        .unwrap_or(data.len());
    let end = data
        .iter()
        .rposition(|byte| !is_ows(byte))
        .map_or(start, |end| end + 1);
    &data[start..end]
}

/// The outcome of parsing from the start of a buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed<T> {
    /// What was received is a valid beginning; more bytes are needed.
    Incomplete,
    /// llhttp refuses the bytes.
    Invalid,
    /// Complete, with the number of bytes it took.
    Complete(T, usize),
}

/// A `tchar` of RFC 9110: the characters of a header name.
fn is_token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

/// A byte of a header value: tab, space, visible ASCII and obs-text; every other control
/// byte is refused (probe "control in value").
fn is_value_byte(byte: u8) -> bool {
    byte == b'\t' || byte == b' ' || (0x21..=0x7e).contains(&byte) || byte >= 0x80
}

/// A byte of a request target (probes "tab in url", "DEL in url", "non-ASCII in path",
/// "brackets and quotes in url").
fn is_target_byte(byte: u8) -> bool {
    (0x21..=0x7e).contains(&byte)
}

struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

/// `Err(true)`: the data ended (incomplete), `Err(false)`: invalid.
type Step<T> = Result<T, bool>;

impl Cursor<'_> {
    fn peek(&self) -> Step<u8> {
        self.data.get(self.at).copied().ok_or(true)
    }

    fn next(&mut self) -> Step<u8> {
        let byte = self.peek()?;
        self.at += 1;
        Ok(byte)
    }

    fn expect(&mut self, wanted: u8) -> Step<()> {
        if self.next()? == wanted {
            Ok(())
        } else {
            Err(false)
        }
    }

    /// A line end: CR LF. A bare LF or a CR without LF is invalid (probes "bare LF",
    /// "bare CR", "bare LF after headers").
    fn crlf(&mut self) -> Step<()> {
        self.expect(b'\r')?;
        self.expect(b'\n')
    }
}

/// Parse a request head from the start of `data`.
pub fn parse_head(data: &[u8]) -> Parsed<Head> {
    let mut cursor = Cursor { data, at: 0 };
    let result = head(&mut cursor);
    match result {
        Ok(head) => Parsed::Complete(head, cursor.at),
        Err(true) if data.len() <= MAX_HEAD => Parsed::Incomplete,
        Err(_) => Parsed::Invalid,
    }
}

/// Where [`HeadScanner`] is in a request head: the grammar of [`head`], one byte at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeadPart {
    /// Empty lines before the request line.
    Leading,
    /// The method, from `start`.
    Method { start: usize },
    /// The spaces after the method.
    MethodSpaces,
    /// The target, `length` bytes so far.
    Target { length: usize },
    /// The spaces before the version.
    VersionSpaces,
    /// The version, `index` bytes of `HTTP/<digit>.<digit>` so far; `major` its sixth.
    Version { index: u8, major: u8 },
    /// The CR at the end of the request line.
    RequestLineCr,
    /// The LF at the end of the request line.
    RequestLineLf,
    /// The field lines.
    Fields(FieldLine),
}

/// Where a scanner is in the field lines of a head or of the trailers: the grammar of
/// [`headers`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldLine {
    /// The start of a line: a name, or the CR of the empty line.
    Start,
    /// The name.
    Name,
    /// Spaces and tabs after the colon.
    Spaces,
    /// The value.
    Value,
    /// The LF after a value.
    ValueLf,
    /// The LF of the empty line that ends the fields.
    EndLf,
}

/// What one byte does to the field lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldStep {
    /// The byte is taken.
    Next(FieldLine),
    /// The byte is the last of the fields.
    End,
    /// llhttp refuses the byte.
    Invalid,
}

impl FieldLine {
    /// The state after `byte`.
    fn step(self, byte: u8) -> FieldStep {
        match self {
            Self::Start if byte == b'\r' => FieldStep::Next(Self::EndLf),
            // No name, or a continuation line (obs-fold).
            Self::Start | Self::Name if is_token(byte) => FieldStep::Next(Self::Name),
            Self::Name if byte == b':' => FieldStep::Next(Self::Spaces),
            Self::Spaces if byte == b' ' || byte == b'\t' => FieldStep::Next(Self::Spaces),
            Self::Spaces | Self::Value if byte == b'\r' => FieldStep::Next(Self::ValueLf),
            Self::Spaces | Self::Value if is_value_byte(byte) => FieldStep::Next(Self::Value),
            Self::ValueLf if byte == b'\n' => FieldStep::Next(Self::Start),
            Self::EndLf if byte == b'\n' => FieldStep::End,
            _ => FieldStep::Invalid,
        }
    }
}

/// Finds the end of a request head in the bytes a connection receives, looking at each
/// byte once, and parses the head with [`parse_head`] once it is complete.
///
/// It refuses an invalid byte as soon as it arrives, where [`parse_head`] on the bytes
/// received so far would answer [`Parsed::Invalid`] (the test `head_scanner` compares the
/// two on every prefix of the wire probes).
#[derive(Clone, Debug)]
pub struct HeadScanner {
    part: HeadPart,
    /// The bytes of the buffer looked at so far.
    at: usize,
    /// The bytes looked at since the scanner was made, the final parses included.
    examined: u64,
}

impl Default for HeadScanner {
    fn default() -> Self {
        Self {
            part: HeadPart::Leading,
            at: 0,
            examined: 0,
        }
    }
}

impl HeadScanner {
    /// Look at the bytes of `data` after those seen at the last call; `data` holds the
    /// bytes of the head from its first byte (those of the last call and the new ones).
    /// After [`Parsed::Complete`] the scanner starts again with the next head, whose
    /// first byte is at the start of the next `data`.
    pub fn scan(&mut self, data: &[u8]) -> Parsed<Head> {
        let mut at = self.at;
        let result = loop {
            let Some(&byte) = data.get(at) else {
                break None;
            };
            self.examined += 1;
            let next = match self.part {
                HeadPart::Leading if byte == b'\r' || byte == b'\n' => Some(HeadPart::Leading),
                HeadPart::Leading => {
                    // The byte is the first of the method: look at it again there.
                    self.part = HeadPart::Method { start: at };
                    self.examined -= 1;
                    continue;
                }
                HeadPart::Method { start } => {
                    let name = data.get(start..at).unwrap_or_default();
                    if byte == b' ' {
                        METHODS
                            .iter()
                            .any(|method| method.as_bytes() == name)
                            .then_some(HeadPart::MethodSpaces)
                    } else {
                        let prefix = data.get(start..=at).unwrap_or_default();
                        METHODS
                            .iter()
                            .any(|method| method.as_bytes().starts_with(prefix))
                            .then_some(HeadPart::Method { start })
                    }
                }
                HeadPart::MethodSpaces if byte == b' ' => Some(HeadPart::MethodSpaces),
                HeadPart::MethodSpaces if is_target_byte(byte) => {
                    Some(HeadPart::Target { length: 1 })
                }
                HeadPart::Target { length } if is_target_byte(byte) => {
                    (length < MAX_HEAD).then_some(HeadPart::Target { length: length + 1 })
                }
                HeadPart::Target { .. } if byte == b' ' => Some(HeadPart::VersionSpaces),
                // A request line without a version (HTTP/0.9).
                HeadPart::Target { .. } if byte == b'\r' => Some(HeadPart::RequestLineLf),
                HeadPart::VersionSpaces if byte == b' ' => Some(HeadPart::VersionSpaces),
                HeadPart::VersionSpaces => {
                    self.part = HeadPart::Version { index: 0, major: 0 };
                    self.examined -= 1;
                    continue;
                }
                HeadPart::Version { index, major } => match index {
                    0..=4 => (b"HTTP/".get(usize::from(index)) == Some(&byte)).then_some(
                        HeadPart::Version {
                            index: index + 1,
                            major,
                        },
                    ),
                    5 => Some(HeadPart::Version {
                        index: 6,
                        major: byte,
                    }),
                    6 => (byte == b'.').then_some(HeadPart::Version { index: 7, major }),
                    _ => {
                        let supported = major.is_ascii_digit()
                            && byte.is_ascii_digit()
                            && matches!(
                                (major - b'0', byte - b'0'),
                                (0, 9) | (1, 0) | (1, 1) | (2, 0)
                            );
                        supported.then_some(HeadPart::RequestLineCr)
                    }
                },
                HeadPart::RequestLineCr if byte == b'\r' => Some(HeadPart::RequestLineLf),
                HeadPart::RequestLineLf if byte == b'\n' => {
                    Some(HeadPart::Fields(FieldLine::Start))
                }
                HeadPart::Fields(line) => match line.step(byte) {
                    FieldStep::Next(line) => Some(HeadPart::Fields(line)),
                    FieldStep::End => break Some(at + 1),
                    FieldStep::Invalid => None,
                },
                _ => None,
            };
            let Some(next) = next else {
                *self = Self {
                    examined: self.examined,
                    ..Self::default()
                };
                return Parsed::Invalid;
            };
            self.part = next;
            at += 1;
        };
        let Some(end) = result else {
            self.at = at;
            if data.len() > MAX_HEAD {
                return Parsed::Invalid;
            }
            return Parsed::Incomplete;
        };
        *self = Self {
            examined: self.examined + end as u64,
            ..Self::default()
        };
        match parse_head(data.get(..end).unwrap_or_default()) {
            Parsed::Complete(head, used) => Parsed::Complete(head, used),
            Parsed::Incomplete | Parsed::Invalid => Parsed::Invalid,
        }
    }

    /// The bytes looked at since the scanner was made, the final parses included.
    pub fn examined(&self) -> u64 {
        self.examined
    }
}

fn head(cursor: &mut Cursor<'_>) -> Step<Head> {
    // Empty lines before the request line are skipped (probe "only CRLF before request").
    while matches!(cursor.peek()?, b'\r' | b'\n') {
        cursor.at += 1;
    }
    let method = method(cursor)?;
    // One or more spaces (probe "two spaces after method").
    cursor.expect(b' ')?;
    while cursor.peek()? == b' ' {
        cursor.at += 1;
    }
    let start = cursor.at;
    while is_target_byte(cursor.peek()?) {
        cursor.at += 1;
        if cursor.at - start > MAX_HEAD {
            return Err(false);
        }
    }
    let target = cursor.data[start..cursor.at].to_vec();
    if target.is_empty() {
        return Err(false);
    }
    let version = match cursor.peek()? {
        b' ' => {
            while cursor.peek()? == b' ' {
                cursor.at += 1;
            }
            let version = version(cursor)?;
            cursor.crlf()?;
            version
        }
        // A request line without a version is HTTP/0.9 (probe "no version").
        b'\r' => {
            cursor.crlf()?;
            (0, 9)
        }
        _ => return Err(false),
    };
    let mut headers = headers(cursor)?;
    let framing = framing(&headers).ok_or(false)?;
    // uvicorn's `on_header`: llhttp keeps the white space after a value.
    for (_, value) in &mut headers {
        let end = value.iter().rposition(|byte| !matches!(byte, b' ' | b'\t'));
        value.truncate(end.map_or(0, |last| last + 1));
    }
    let mut head = Head {
        method,
        target,
        version,
        headers,
        framing,
        upgrade: false,
    };
    let has_upgrade = head.headers.iter().any(|(name, _)| name == b"upgrade");
    head.upgrade = has_upgrade
        && head
            .connection_tokens()
            .iter()
            .any(|token| token == b"upgrade");
    Ok(head)
}

fn method(cursor: &mut Cursor<'_>) -> Step<String> {
    let start = cursor.at;
    loop {
        let byte = cursor.peek()?;
        if byte == b' ' {
            break;
        }
        cursor.at += 1;
        let prefix = &cursor.data[start..cursor.at];
        if !METHODS
            .iter()
            .any(|method| method.as_bytes().starts_with(prefix))
        {
            return Err(false);
        }
    }
    let name = &cursor.data[start..cursor.at];
    METHODS
        .iter()
        .find(|method| method.as_bytes() == name)
        .map(|method| (*method).to_owned())
        .ok_or(false)
}

/// `HTTP/<digit>.<digit>` with the versions llhttp accepts (probes "http 0.9", "http 2.0";
/// "http 1.2", "http 3.0", "http 1.10" and "lower case http" are refused).
fn version(cursor: &mut Cursor<'_>) -> Step<(u8, u8)> {
    for &wanted in b"HTTP/" {
        cursor.expect(wanted)?;
    }
    let major = cursor.next()?;
    cursor.expect(b'.')?;
    let minor = cursor.next()?;
    if !major.is_ascii_digit() || !minor.is_ascii_digit() {
        return Err(false);
    }
    let version = (major - b'0', minor - b'0');
    if matches!(version, (0, 9) | (1, 0) | (1, 1) | (2, 0)) {
        Ok(version)
    } else {
        Err(false)
    }
}

fn headers(cursor: &mut Cursor<'_>) -> Step<Vec<(Vec<u8>, Vec<u8>)>> {
    let mut headers = Vec::new();
    loop {
        let first = cursor.peek()?;
        if first == b'\r' {
            cursor.crlf()?;
            return Ok(headers);
        }
        let start = cursor.at;
        while is_token(cursor.peek()?) {
            cursor.at += 1;
        }
        let name = cursor.data[start..cursor.at].to_ascii_lowercase();
        // No name, a space before the colon, a line without a colon or a continuation
        // line (obs-fold) is refused.
        if name.is_empty() {
            return Err(false);
        }
        cursor.expect(b':')?;
        while matches!(cursor.peek()?, b' ' | b'\t') {
            cursor.at += 1;
        }
        let start = cursor.at;
        loop {
            let byte = cursor.peek()?;
            if byte == b'\r' {
                break;
            }
            if !is_value_byte(byte) {
                return Err(false);
            }
            cursor.at += 1;
        }
        let value = cursor.data[start..cursor.at].to_vec();
        cursor.crlf()?;
        headers.push((name, value));
    }
}

/// The framing of the body from the fields, `None` where llhttp refuses them: a
/// `content-length` twice, one that is not digits with optional white space after
/// them (probes "content-length plus", "negative content-length", "content-length huge",
/// "two content-lengths"), `transfer-encoding` together with `content-length`
/// (probe "chunked and content-length"), or transfer codings without exactly one
/// `chunked` in last position (probes "gzip then chunked", "chunked then gzip").
fn framing(headers: &[(Vec<u8>, Vec<u8>)]) -> Option<Framing> {
    let mut length: Option<u64> = None;
    let mut chunked: Option<bool> = None;
    for (name, value) in headers {
        if name == b"content-length" {
            if length.is_some() {
                return None;
            }
            let digits = value
                .iter()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if digits == 0
                || !value[digits..]
                    .iter()
                    .all(|&byte| byte == b' ' || byte == b'\t')
            {
                return None;
            }
            let mut number: u64 = 0;
            for &byte in &value[..digits] {
                number = number
                    .checked_mul(10)?
                    .checked_add(u64::from(byte - b'0'))?;
            }
            length = Some(number);
        } else if name == b"transfer-encoding" {
            // A second field continues the list. Nothing may follow chunked.
            for coding in value.split(|&byte| byte == b',') {
                if chunked == Some(true) {
                    return None;
                }
                chunked = Some(trim_ows(coding).eq_ignore_ascii_case(b"chunked"));
            }
        }
    }
    match (chunked, length) {
        (Some(_), Some(_)) | (Some(false), None) => None,
        (Some(true), None) => Some(Framing::Chunked),
        (None, Some(length)) => Some(Framing::Length(length)),
        (None, None) => Some(Framing::None),
    }
}

/// The longest chunk-size line, its extension included, without its CR LF. The reference
/// has no bound (llhttp skips an extension without keeping it); the port refuses a longer
/// line as malformed. Chunk extensions are not used by any client of EOS.
pub const MAX_CHUNK_LINE: usize = 64 << 10;

/// The most bytes of the trailer fields of a chunked body, the empty line included. The
/// reference has no bound (uvicorn appends each field to the headers of the request); the
/// port refuses more as malformed.
pub const MAX_TRAILERS: usize = 64 << 10;

/// Where a chunk-size line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkPart {
    /// The hex digits of the size.
    Digits,
    /// The extension after `;`.
    Extension,
    /// The LF at the end of the line.
    Lf,
}

/// A chunk-size line, read as its bytes arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkLine {
    part: ChunkPart,
    size: u64,
    /// The bytes of the line so far, without its LF.
    length: usize,
}

impl ChunkLine {
    const START: Self = Self {
        part: ChunkPart::Digits,
        size: 0,
        length: 0,
    };
}

/// The trailer fields, read as their bytes arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrailerLines {
    line: FieldLine,
    /// The bytes of the trailers so far.
    length: usize,
    /// Only a name short enough to be a framing field needs to be kept.
    name: [u8; b"transfer-encoding".len()],
    name_len: usize,
}

impl TrailerLines {
    fn step(&mut self, byte: u8) -> FieldStep {
        if self.line == FieldLine::Start {
            self.name_len = 0;
        }
        let step = self.line.step(byte);
        match step {
            FieldStep::Next(FieldLine::Name) => {
                if let Some(slot) = self.name.get_mut(self.name_len) {
                    *slot = byte.to_ascii_lowercase();
                }
                self.name_len += 1;
            }
            FieldStep::Next(FieldLine::Spaces)
                if self.line == FieldLine::Name
                    && matches!(
                        self.name.get(..self.name_len),
                        Some(b"content-length" | b"transfer-encoding")
                    ) =>
            {
                return FieldStep::Invalid;
            }
            _ => {}
        }
        step
    }
}

/// The state of a body being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyState {
    /// `n` more bytes of a body of known length.
    Length(u64),
    /// In the size line of a chunk.
    ChunkSize(ChunkLine),
    /// `n` more bytes of the data of a chunk.
    ChunkData(u64),
    /// The CR LF after the data of a chunk.
    ChunkEnd,
    /// The trailer fields after the last chunk.
    Trailers(TrailerLines),
    /// The body is complete.
    Done,
}

impl BodyState {
    /// The state at the start of a body.
    pub fn new(framing: Framing) -> Self {
        match framing {
            Framing::None | Framing::Length(0) => Self::Done,
            Framing::Length(length) => Self::Length(length),
            Framing::Chunked => Self::ChunkSize(ChunkLine::START),
        }
    }
}

/// Read as much of a body as `data` holds: the body bytes go to `out`. Returns the number
/// of bytes of `data` used, `None` for a body llhttp refuses (probes "bad chunk size",
/// "chunk size with space", "chunk without CRLF after data") and for a chunk-size line or
/// trailers beyond [`MAX_CHUNK_LINE`] or [`MAX_TRAILERS`].
///
/// A chunk-size line and the trailers are taken byte by byte as they arrive, so that only
/// the CR after the data of a chunk is ever left in `data`.
pub fn read_body(state: &mut BodyState, data: &[u8], out: &mut Vec<u8>) -> Option<usize> {
    read_body_limited(state, data, Some(out), None).ok()
}

pub(crate) enum BodyError {
    Invalid,
    TooLarge,
}

/// As `read_body`, discarding data after the answer. The connection checks
/// Content-Length at the head. For chunked bodies, count only the data.
pub(crate) fn read_body_limited(
    state: &mut BodyState,
    data: &[u8],
    mut out: Option<&mut Vec<u8>>,
    limit: Option<usize>,
) -> Result<usize, BodyError> {
    let mut used = 0;
    loop {
        let rest = data.get(used..).unwrap_or_default();
        match state {
            BodyState::Done => return Ok(used),
            BodyState::Length(left) => {
                let take = usize::try_from(*left).map_or(rest.len(), |left| left.min(rest.len()));
                if let Some(out) = &mut out {
                    out.extend_from_slice(rest.get(..take).unwrap_or_default());
                }
                used += take;
                *left -= take as u64;
                if *left == 0 {
                    *state = BodyState::Done;
                }
                return Ok(used);
            }
            BodyState::ChunkData(left) => {
                let take = usize::try_from(*left).map_or(rest.len(), |left| left.min(rest.len()));
                if let Some(out) = &mut out {
                    out.extend_from_slice(rest.get(..take).unwrap_or_default());
                }
                used += take;
                *left -= take as u64;
                if *left > 0 {
                    return Ok(used);
                }
                *state = BodyState::ChunkEnd;
            }
            BodyState::ChunkEnd => match rest {
                [] | [b'\r'] => return Ok(used),
                [b'\r', b'\n', ..] => {
                    used += 2;
                    *state = BodyState::ChunkSize(ChunkLine::START);
                }
                _ => return Err(BodyError::Invalid),
            },
            BodyState::ChunkSize(line) => {
                let Some(&byte) = rest.first() else {
                    return Ok(used);
                };
                used += 1;
                if let Some(size) = chunk_line_step(line, byte).ok_or(BodyError::Invalid)? {
                    // Check each declared chunk before retaining any of its data.
                    if let (Some(limit), Some(out)) = (limit, &out)
                        && size > limit.saturating_sub(out.len()) as u64
                    {
                        return Err(BodyError::TooLarge);
                    }
                    *state = if size == 0 {
                        BodyState::Trailers(TrailerLines {
                            line: FieldLine::Start,
                            length: 0,
                            name: [0; b"transfer-encoding".len()],
                            name_len: 0,
                        })
                    } else {
                        BodyState::ChunkData(size)
                    };
                }
            }
            BodyState::Trailers(trailers) => {
                let Some(&byte) = rest.first() else {
                    return Ok(used);
                };
                used += 1;
                trailers.length += 1;
                if trailers.length > MAX_TRAILERS {
                    return Err(BodyError::Invalid);
                }
                match trailers.step(byte) {
                    FieldStep::Next(line) => trailers.line = line,
                    FieldStep::End => *state = BodyState::Done,
                    FieldStep::Invalid => return Err(BodyError::Invalid),
                }
            }
        }
    }
}

/// One byte of a chunk-size line: hex digits, an optional extension after `;`, CR LF.
/// `Some(Some(size))` at the end of the line, `Some(None)` before it, `None` where llhttp
/// refuses the byte or the line is longer than [`MAX_CHUNK_LINE`].
fn chunk_line_step(line: &mut ChunkLine, byte: u8) -> Option<Option<u64>> {
    if line.part == ChunkPart::Lf {
        return (byte == b'\n').then_some(Some(line.size));
    }
    line.length += 1;
    if line.length > MAX_CHUNK_LINE + 1 {
        return None;
    }
    match line.part {
        ChunkPart::Digits => {
            if let Some(value) = (byte as char).to_digit(16) {
                line.size = line
                    .size
                    .checked_mul(16)
                    .and_then(|size| size.checked_add(u64::from(value)))?;
            } else if line.length == 1 {
                return None;
            } else if byte == b';' {
                line.part = ChunkPart::Extension;
            } else if byte == b'\r' {
                line.part = ChunkPart::Lf;
            } else {
                return None;
            }
        }
        ChunkPart::Extension => {
            if byte == b'\r' {
                line.part = ChunkPart::Lf;
            } else if !is_value_byte(byte) {
                return None;
            }
        }
        ChunkPart::Lf => {}
    }
    Some(None)
}

/// Whether the bytes after a request head are a valid beginning: the rest of its body
/// and the requests sent after it on the connection. llhttp parses every byte uvicorn
/// received before the application runs, so an invalid request later in the same data
/// is answered with the 400 before the earlier request (probe "pipelined after garbage").
pub fn valid_ahead(state: &BodyState, data: &[u8]) -> bool {
    let mut state = state.clone();
    let mut sink = Vec::new();
    let mut at = 0;
    loop {
        let Some(used) = read_body(&mut state, &data[at..], &mut sink) else {
            return false;
        };
        sink.clear();
        at += used;
        if state != BodyState::Done || at >= data.len() {
            return true;
        }
        match parse_head(&data[at..]) {
            Parsed::Incomplete => return true,
            Parsed::Invalid => return false,
            Parsed::Complete(head, used) => {
                at += used;
                state = BodyState::new(head.framing);
            }
        }
    }
}

/// The parts of a request target that uvicorn reads from httptools' `parse_url`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The path (`raw_path`), ASCII.
    pub path: Vec<u8>,
    /// The query without `?`, empty if none.
    pub query: Vec<u8>,
}

/// httptools' `parse_url` (http-parser's `http_parser_parse_url`): an origin form
/// (`/path?query#fragment`, also `*`) or an absolute form (`scheme://authority/path...`,
/// whose authority uvicorn ignores, probes "absolute form", "absolute with userinfo").
/// `None` where it fails: another first character (probe "empty path"), an absolute form
/// without a path (probe "absolute without path").
pub fn parse_target(target: &[u8]) -> Option<Target> {
    if target.len() > MAX_TARGET {
        return None;
    }
    let rest = match target.first()? {
        b'/' | b'*' => target,
        first if first.is_ascii_alphabetic() => {
            let scheme = target
                .iter()
                .take_while(|byte| byte.is_ascii_alphabetic())
                .count();
            let after = target[scheme..].strip_prefix(b"://")?;
            let authority = after
                .iter()
                .position(|byte| matches!(byte, b'/' | b'?' | b'#'))
                .unwrap_or(after.len());
            if authority == 0
                || !after[..authority]
                    .iter()
                    .all(|&byte| is_authority_byte(byte))
            {
                return None;
            }
            let path = &after[authority..];
            if !path.starts_with(b"/") {
                return None;
            }
            path
        }
        _ => return None,
    };
    let end = rest
        .iter()
        .position(|&byte| byte == b'#')
        .unwrap_or(rest.len());
    let rest = &rest[..end];
    Some(match rest.iter().position(|&byte| byte == b'?') {
        Some(question) => Target {
            path: rest[..question].to_vec(),
            query: rest[question + 1..].to_vec(),
        },
        None => Target {
            path: rest.to_vec(),
            query: Vec::new(),
        },
    })
}

/// A byte of the authority of an absolute target in http-parser.
fn is_authority_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=%:@[]".contains(&byte)
}
