//! The exceptions a caller of `requests` and `urllib.request` sees
//! (`requests/exceptions.py`, `urllib/error.py`), with their class hierarchy.
//!
//! An error is its class, its text (`str(error)`) and, for the errors `requests` raises
//! with a response (`HTTPError` of `raise_for_status`, `TooManyRedirects`), that
//! response (`error.response`). [`Error::is_instance`] answers `isinstance(error, C)`
//! for the classes the call sites catch; the golden case `requests/client/hierarchy`
//! holds the hierarchy of the reference.

use std::fmt;

use eos_numeric::PyException;

use crate::response::Response;

/// The class of an [`Error`]: `type(error).__name__`, with its bases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// `requests.exceptions.RequestException` (an `OSError`).
    RequestException,
    /// `requests.exceptions.ConnectionError`.
    ConnectionError,
    /// `requests.exceptions.ProxyError` (a `ConnectionError`).
    ProxyError,
    /// `requests.exceptions.SSLError` (a `ConnectionError`).
    SslError,
    /// `requests.exceptions.Timeout`.
    Timeout,
    /// `requests.exceptions.ConnectTimeout` (a `ConnectionError` and a `Timeout`).
    ConnectTimeout,
    /// `requests.exceptions.ReadTimeout` (a `Timeout`).
    ReadTimeout,
    /// `requests.exceptions.HTTPError`.
    HttpError,
    /// `requests.exceptions.TooManyRedirects`.
    TooManyRedirects,
    /// `requests.exceptions.InvalidURL` (also a `ValueError`).
    InvalidUrl,
    /// `requests.exceptions.MissingSchema` (also a `ValueError`).
    MissingSchema,
    /// `requests.exceptions.InvalidSchema` (also a `ValueError`).
    InvalidSchema,
    /// `requests.exceptions.InvalidHeader` (also a `ValueError`).
    InvalidHeader,
    /// `requests.exceptions.InvalidJSONError`.
    InvalidJsonError,
    /// `requests.exceptions.JSONDecodeError` (an `InvalidJSONError` and a `ValueError`).
    JsonDecodeError,
    /// `requests.exceptions.ChunkedEncodingError`.
    ChunkedEncodingError,
    /// `requests.exceptions.ContentDecodingError`.
    ContentDecodingError,
    /// `requests.exceptions.RetryError`.
    RetryError,
    /// `urllib.error.URLError` (an `OSError`).
    UrlError,
    /// `urllib.error.HTTPError` (a `URLError`).
    UrllibHttpError,
    /// `TimeoutError` (an `OSError`): what `urlopen` lets through of a read timeout.
    TimeoutError,
    /// `OSError` itself.
    OsError,
    /// `http.client.RemoteDisconnected` (a `ConnectionResetError`, an `OSError`).
    RemoteDisconnected,
    /// Another exception of `http.client` (an `HTTPException`), by its class name:
    /// `BadStatusLine`, `IncompleteRead`, `LineTooLong`, `UnknownProtocol`, `InvalidURL`.
    HttpException(&'static str),
    /// `ValueError` itself (the checks of `http.client` and urllib3).
    ValueError,
    /// `UnicodeEncodeError` (a `UnicodeError`, a `ValueError`).
    UnicodeEncodeError,
    /// `UnicodeDecodeError` (a `UnicodeError`, a `ValueError`).
    UnicodeDecodeError,
    /// `TypeError`.
    TypeError,
    /// `RuntimeError`.
    RuntimeError,
    /// `RecursionError` (a `RuntimeError`) of `json.dumps` and `json.loads`.
    RecursionError,
    /// `MemoryError`.
    MemoryError,
    /// What the port refuses because the reference's answer is not ported (a typed
    /// error, documented in `rust/PORTING.md`).
    Unported,
}

impl Class {
    /// `type(error).__name__`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::RequestException => "RequestException",
            Self::ConnectionError => "ConnectionError",
            Self::ProxyError => "ProxyError",
            Self::SslError => "SSLError",
            Self::Timeout => "Timeout",
            Self::ConnectTimeout => "ConnectTimeout",
            Self::ReadTimeout => "ReadTimeout",
            Self::HttpError | Self::UrllibHttpError => "HTTPError",
            Self::TooManyRedirects => "TooManyRedirects",
            Self::InvalidUrl => "InvalidURL",
            Self::MissingSchema => "MissingSchema",
            Self::InvalidSchema => "InvalidSchema",
            Self::InvalidHeader => "InvalidHeader",
            Self::InvalidJsonError => "InvalidJSONError",
            Self::JsonDecodeError => "JSONDecodeError",
            Self::ChunkedEncodingError => "ChunkedEncodingError",
            Self::ContentDecodingError => "ContentDecodingError",
            Self::RetryError => "RetryError",
            Self::UrlError => "URLError",
            Self::TimeoutError => "TimeoutError",
            Self::OsError => "OSError",
            Self::RemoteDisconnected => "RemoteDisconnected",
            Self::HttpException(name) => name,
            Self::ValueError => "ValueError",
            Self::UnicodeEncodeError => "UnicodeEncodeError",
            Self::UnicodeDecodeError => "UnicodeDecodeError",
            Self::TypeError => "TypeError",
            Self::RuntimeError => "RuntimeError",
            Self::RecursionError => "RecursionError",
            Self::MemoryError => "MemoryError",
            Self::Unported => "Unported",
        }
    }

    /// The classes this one is a subclass of, itself included, by the names of the
    /// golden case `requests/client/hierarchy` (`urllib.HTTPError` for the `HTTPError` of
    /// `urllib.error`).
    #[must_use]
    pub fn bases(self) -> &'static [&'static str] {
        const REQUEST: &str = "RequestException";
        match self {
            Self::RequestException => &[REQUEST, "OSError"],
            Self::ConnectionError => &[REQUEST, "ConnectionError", "OSError"],
            Self::ProxyError => &[REQUEST, "ConnectionError", "ProxyError", "OSError"],
            Self::SslError => &[REQUEST, "ConnectionError", "SSLError", "OSError"],
            Self::Timeout => &[REQUEST, "Timeout", "OSError"],
            Self::ConnectTimeout => &[
                REQUEST,
                "ConnectionError",
                "Timeout",
                "ConnectTimeout",
                "OSError",
            ],
            Self::ReadTimeout => &[REQUEST, "Timeout", "ReadTimeout", "OSError"],
            Self::HttpError => &[REQUEST, "HTTPError", "OSError"],
            Self::TooManyRedirects => &[REQUEST, "TooManyRedirects", "OSError"],
            Self::InvalidUrl => &[REQUEST, "InvalidURL", "ValueError", "OSError"],
            Self::MissingSchema => &[REQUEST, "MissingSchema", "ValueError", "OSError"],
            Self::InvalidSchema => &[REQUEST, "InvalidSchema", "ValueError", "OSError"],
            Self::InvalidHeader => &[REQUEST, "InvalidHeader", "ValueError", "OSError"],
            Self::InvalidJsonError => &[REQUEST, "InvalidJSONError", "OSError"],
            Self::JsonDecodeError => &[
                REQUEST,
                "InvalidJSONError",
                "JSONDecodeError",
                "ValueError",
                "OSError",
            ],
            Self::ChunkedEncodingError => &[REQUEST, "ChunkedEncodingError", "OSError"],
            Self::ContentDecodingError => &[REQUEST, "ContentDecodingError", "OSError"],
            Self::RetryError => &[REQUEST, "RetryError", "OSError"],
            Self::UrlError => &["URLError", "OSError"],
            Self::UrllibHttpError => &["URLError", "urllib.HTTPError", "OSError"],
            Self::TimeoutError => &["OSError", "TimeoutError"],
            Self::OsError | Self::RemoteDisconnected => &["OSError"],
            Self::HttpException(_) => &[],
            Self::ValueError => &["ValueError"],
            Self::UnicodeEncodeError | Self::UnicodeDecodeError => &["ValueError", "UnicodeError"],
            Self::TypeError => &["TypeError"],
            Self::RuntimeError | Self::RecursionError => &["RuntimeError"],
            Self::MemoryError | Self::Unported => &[],
        }
    }
}

/// An exception of the reference: class, `str(error)` and the response it carries.
#[derive(Clone, Debug)]
pub struct Error {
    class: Class,
    message: String,
    told: Option<String>,
    response: Option<Box<Response>>,
}

/// The result of a call that raises as the reference raises.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// An error of `class` with the text `message`.
    #[must_use]
    pub fn new(class: Class, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            told: None,
            response: None,
        }
    }

    /// The same error with the text of [`Error::told`].
    #[must_use]
    pub(crate) fn telling(mut self, told: impl Into<String>) -> Self {
        self.told = Some(told.into());
        self
    }

    /// The typed refusal of an input whose answer the port does not reproduce.
    #[must_use]
    pub fn unported(message: impl Into<String>) -> Self {
        Self::new(Class::Unported, message)
    }

    /// The same error carrying `response` (`error.response`).
    #[must_use]
    pub fn with_response(mut self, response: Response) -> Self {
        self.response = Some(Box::new(response));
        self
    }

    /// The class.
    #[must_use]
    pub fn class(&self) -> Class {
        self.class
    }

    /// `str(error)`.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// What a log or a report says of the error. `str(error)` quotes the URL, the header it
    /// refuses and what the server sent. This text names the server by its address only.
    #[must_use]
    pub fn told(&self) -> &str {
        if let Some(told) = &self.told {
            return told;
        }
        match self.class {
            // The texts of these classes hold hosts, numbers and errors of the system.
            Class::ConnectionError
            | Class::SslError
            | Class::Timeout
            | Class::ConnectTimeout
            | Class::ReadTimeout
            | Class::TimeoutError
            | Class::TooManyRedirects
            | Class::JsonDecodeError
            | Class::UnicodeDecodeError
            | Class::RemoteDisconnected => &self.message,
            _ => self.class.name(),
        }
    }

    /// `error.response`: the response of an `HTTPError` or `TooManyRedirects`.
    #[must_use]
    pub fn response(&self) -> Option<&Response> {
        self.response.as_deref()
    }

    /// `isinstance(error, <name>)`, with the names of [`Class::bases`].
    #[must_use]
    pub fn is_instance(&self, name: &str) -> bool {
        self.class.bases().contains(&name)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        self.class.name()
    }
}

/// `UnicodeEncodeError` of `text.encode(codec)` where the characters from `start` to
/// `end` (exclusive, counted in characters) cannot be encoded, as CPython words it:
/// `'latin-1' codec can't encode character '€' in position 0: ordinal not in
/// range(256)`.
#[must_use]
pub fn unicode_encode_error(
    codec: &str,
    text: &str,
    start: usize,
    end: usize,
    limit: u32,
) -> Error {
    let message = if end - start == 1 {
        let c = text.chars().nth(start).unwrap_or('\0');
        format!(
            "'{codec}' codec can't encode character '{}' in position {start}: ordinal not in range({limit})",
            escape_char(c)
        )
    } else {
        format!(
            "'{codec}' codec can't encode characters in position {start}-{}: ordinal not in range({limit})",
            end - 1
        )
    };
    Error::new(Class::UnicodeEncodeError, message)
}

/// The escape of a character in the message of a `UnicodeEncodeError` (`\xe9`,
/// `€`, `\U0001f600`).
fn escape_char(c: char) -> String {
    let point = u32::from(c);
    if point < 0x100 {
        format!("\\x{point:02x}")
    } else if point < 0x10000 {
        format!("\\u{point:04x}")
    } else {
        format!("\\U{point:08x}")
    }
}

/// Encodes `text` with a one-byte codec whose code points end below `limit` (`ascii`:
/// 128, `latin-1`: 256), or the `UnicodeEncodeError` of the first run of characters it
/// cannot encode.
///
/// # Errors
///
/// `UnicodeEncodeError` as CPython words it.
pub fn encode_below(codec: &str, text: &str, limit: u32) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    for (index, &c) in chars.iter().enumerate() {
        let point = u32::from(c);
        if point >= limit {
            let end = chars[index..]
                .iter()
                .position(|&d| u32::from(d) < limit)
                .map_or(chars.len(), |offset| index + offset);
            return Err(unicode_encode_error(codec, text, index, end, limit));
        }
        out.push(u8::try_from(point).unwrap_or(0));
    }
    Ok(out)
}
