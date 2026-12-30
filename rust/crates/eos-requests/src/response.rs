//! The response of a request as `requests` hands it to a caller (`requests/models.py`,
//! `Response`): the attributes the call sites read and `ok`, `raise_for_status`,
//! `text` and `json`.

use eos_coremodel::pyjson;
use eos_pydantic::value::Value;

use crate::codecs::{self, Lookup};
use crate::error::{Class, Error, Result};
use crate::headers::Headers;
use crate::prepare::PreparedRequest;

/// `REDIRECT_STATI`: the codes `is_redirect` follows with a `Location`.
pub const REDIRECT_STATI: [u16; 5] = [301, 302, 303, 307, 308];

/// `requests.Response`.
#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    /// `status_code`.
    pub status_code: u16,
    /// `reason`: the reason phrase as `http.client` decodes it (ISO-8859-1), stripped.
    pub reason: String,
    /// `headers`.
    pub headers: Headers,
    /// `url`: the URL of the request that got this response.
    pub url: String,
    /// `encoding`: from the `Content-Type` header (`get_encoding_from_headers`).
    pub encoding: Option<String>,
    /// `content`.
    pub content: Vec<u8>,
    /// `history`: the redirect responses before this one, oldest first. The responses in
    /// it carry no `history` of their own (the reference gives each the responses
    /// before it; no call site reads them).
    pub history: Vec<Response>,
    /// `request`.
    pub request: PreparedRequest,
}

/// `requests.utils.get_encoding_from_headers`: the `charset` parameter of
/// `Content-Type`, stripped of quotes; `ISO-8859-1` for a type with `text` in it;
/// `utf-8` for one with `application/json` in it.
#[must_use]
pub fn get_encoding_from_headers(headers: &Headers) -> Option<String> {
    let content_type = headers.get("content-type").filter(|t| !t.is_empty())?;
    let mut tokens = content_type.split(';');
    let media = eos_time::pystr::strip(tokens.next().unwrap_or(""));
    let strip_chars: &[char] = &['"', '\'', ' '];
    let mut charset = None;
    for param in tokens {
        let param = eos_time::pystr::strip(param);
        if let Some(index) = param.find('=') {
            let key = param[..index].trim_matches(strip_chars);
            let value = param[index + 1..].trim_matches(strip_chars);
            if eos_time::pystr::lower(key) == "charset" {
                charset = Some(value);
            }
        }
    }
    if let Some(charset) = charset {
        return Some(charset.trim_matches(&['\'', '"'][..]).to_owned());
    }
    if media.contains("text") {
        return Some("ISO-8859-1".to_owned());
    }
    if media.contains("application/json") {
        return Some("utf-8".to_owned());
    }
    None
}

impl Response {
    /// `repr(response)`: `<Response [200]>`.
    #[must_use]
    pub fn repr(&self) -> String {
        format!("<Response [{}]>", self.status_code)
    }

    /// `is_redirect`: a `Location` header and a code of [`REDIRECT_STATI`].
    #[must_use]
    pub fn is_redirect(&self) -> bool {
        self.headers.contains("location") && REDIRECT_STATI.contains(&self.status_code)
    }

    /// `raise_for_status()`.
    ///
    /// # Errors
    ///
    /// `HTTPError` with the response for a code from 400 to 599:
    /// `404 Client Error: Not Found for url: <url>`, `500 Server Error: ...`.
    pub fn raise_for_status(&self) -> Result<()> {
        let kind = match self.status_code {
            400..=499 => "Client",
            500..=599 => "Server",
            _ => return Ok(()),
        };
        Err(Error::new(
            Class::HttpError,
            format!(
                "{} {kind} Error: {} for url: {}",
                self.status_code, self.reason, self.url
            ),
        )
        .with_response(self.clone()))
    }

    /// `ok`: no `HTTPError` from [`Response::raise_for_status`].
    #[must_use]
    pub fn ok(&self) -> bool {
        !(400..600).contains(&self.status_code)
    }

    /// `apparent_encoding`: what `charset_normalizer` detects in the content.
    ///
    /// # Errors
    ///
    /// `Unported` for content that is neither printable ASCII nor UTF-8 text (see
    /// [`codecs::apparent_encoding`]).
    pub fn apparent_encoding(&self) -> Result<&'static str> {
        codecs::apparent_encoding(&self.content)
    }

    /// `text`: the content decoded with `encoding` (or the apparent encoding), errors
    /// replaced; UTF-8 when the codec is unknown or not a text encoding.
    ///
    /// # Errors
    ///
    /// `ValueError` (`embedded null character`) for an encoding with a NUL; `Unported`
    /// for a codec whose decoder is not ported, or the apparent encoding of content that
    /// is neither printable ASCII nor UTF-8 text.
    pub fn text(&self) -> Result<String> {
        if self.content.is_empty() {
            return Ok(String::new());
        }
        let encoding = match &self.encoding {
            Some(encoding) => encoding.clone(),
            None => self.apparent_encoding()?.to_owned(),
        };
        let encoding = if encoding.is_empty() {
            "utf-8".to_owned()
        } else {
            encoding
        };
        if encoding.contains('\0') {
            // `str(content, encoding, ...)` refuses the argument before any lookup.
            return Err(Error::new(Class::ValueError, "embedded null character"));
        }
        match codecs::lookup(&encoding)? {
            Lookup::Text(codec) => codecs::decode_replace(&self.content, codec),
            Lookup::NotText(_) | Lookup::Unknown => Ok(codecs::utf8_replace(&self.content)),
        }
    }

    /// [`Response::text`] for a message: a content whose encoding is not ported is shown as
    /// UTF-8 with replaced errors.
    #[must_use]
    pub fn shown(&self) -> String {
        self.text()
            .unwrap_or_else(|_| codecs::utf8_replace(&self.content))
    }

    /// `json()`: `json.loads` of the content, decoded as `guess_json_utf` guesses when
    /// no encoding is known and the content is longer than 3 bytes, else of `text`.
    ///
    /// # Errors
    ///
    /// `JSONDecodeError` with the text of `json` (`Expecting value: line 1 column 1
    /// (char 0)`), the `ValueError` of an int of more than 4300 digits, `RecursionError`,
    /// `Unported` for a str with a lone surrogate and the errors of [`Response::text`].
    pub fn json(&self) -> Result<Value> {
        let no_encoding = self.encoding.as_deref().is_none_or(str::is_empty);
        if no_encoding
            && self.content.len() > 3
            && let Some(encoding) = codecs::guess_json_utf(&self.content)
            && let Some(text) = codecs::decode_strict(&self.content, encoding)
        {
            return loads(&text);
        }
        loads(&self.text()?)
    }
}

/// `complexjson.loads(text)` with the classes requests gives its errors.
fn loads(text: &str) -> Result<Value> {
    pyjson::loads(text).map_err(|error| match error.class {
        "JSONDecodeError" => Error::new(Class::JsonDecodeError, error.message),
        "ValueError" => Error::new(Class::ValueError, error.message),
        "RecursionError" => Error::new(Class::RecursionError, error.message),
        other => Error::unported(format!("json.loads: {other}: {}", error.message)),
    })
}
