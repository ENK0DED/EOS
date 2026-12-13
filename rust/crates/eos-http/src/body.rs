//! The body of a request as FastAPI 0.162 reads it for an operation with a body parameter
//! (`get_request_handler`, `strict_content_type=True`), and `request.json()` of Starlette.
//!
//! - No body bytes: no body (`Undefined`): the parameter is missing or takes its default.
//! - A JSON content type (`application/json`, `application/<x>+json`, parameters allowed,
//!   as `email.message.Message` reads the type): `json.loads(body)`. A `JSONDecodeError`
//!   is the 422 of `json_invalid`; any other exception (bytes that do not decode) is
//!   Starlette's `HTTPException` 400 `There was an error parsing the body`, which
//!   FastAPI's own handler answers (`{"detail": ...}`), not the EOS problem handler.
//! - Any other content type, or none: the raw bytes go to the validation of the parameter.
//!
//! `json.loads` of bytes decodes them first: the encoding by `json.detect_encoding` (a
//! BOM of UTF-32, UTF-16 or UTF-8, else the zero bytes of the first four), with
//! `surrogatepass`.

use eos_coremodel::pyjson;
use eos_pydantic::value::{Dict, Value};

use crate::problem::{Raised, RequestValidationError, StarletteHttpException};
use crate::request::Request;

/// The body FastAPI hands to the validation of the body parameter.
#[derive(Clone, Debug)]
pub enum Body {
    /// No body bytes (`Undefined`).
    Undefined,
    /// The value of a JSON body.
    Json(Value),
    /// The bytes of a body of another content type.
    Bytes(Vec<u8>),
}

/// Why bytes are no text for `json.loads`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// `UnicodeDecodeError` (bytes of no character, truncated data).
    Invalid,
    /// The text holds a lone surrogate (`surrogatepass`), which a Rust `String` cannot
    /// hold.
    LoneSurrogate,
}

/// `email.message.Message().get_content_type()` for a `content-type` value.
pub fn content_type(value: &str) -> String {
    let main = value.split_once(';').map_or(value, |(main, _)| main);
    let ctype = eos_time::pystr::lower(eos_time::pystr::strip(main));
    if ctype.matches('/').count() != 1 {
        return "text/plain".to_owned();
    }
    ctype
}

/// FastAPI's test of a JSON content type.
pub fn is_json_content_type(value: &str) -> bool {
    let ctype = content_type(value);
    let (main, sub) = ctype.split_once('/').unwrap_or(("", ""));
    main == "application" && (sub == "json" || sub.ends_with("+json"))
}

/// `json.detect_encoding(b)`.
fn detect_encoding(data: &[u8]) -> &'static str {
    if data.starts_with(&[0x00, 0x00, 0xfe, 0xff]) || data.starts_with(&[0xff, 0xfe, 0x00, 0x00]) {
        return "utf-32";
    }
    if data.starts_with(&[0xfe, 0xff]) || data.starts_with(&[0xff, 0xfe]) {
        return "utf-16";
    }
    if data.starts_with(&[0xef, 0xbb, 0xbf]) {
        return "utf-8-sig";
    }
    match data {
        [0, b1, _, _, ..] => {
            if *b1 != 0 {
                "utf-16-be"
            } else {
                "utf-32-be"
            }
        }
        [_, 0, b2, b3, ..] => {
            if *b2 != 0 || *b3 != 0 {
                "utf-16-le"
            } else {
                "utf-32-le"
            }
        }
        [0, _] => "utf-16-be",
        [_, 0] => "utf-16-le",
        _ => "utf-8",
    }
}

/// Code points to text: a surrogate cannot be held.
fn from_code_points(points: impl IntoIterator<Item = u32>) -> Result<String, DecodeError> {
    let mut text = String::new();
    for point in points {
        if (0xd800..=0xdfff).contains(&point) {
            return Err(DecodeError::LoneSurrogate);
        }
        text.push(char::from_u32(point).ok_or(DecodeError::Invalid)?);
    }
    Ok(text)
}

/// UTF-8 with `surrogatepass`: an encoded surrogate (`ED A0..BF xx`) decodes.
fn decode_utf8(data: &[u8]) -> Result<&str, DecodeError> {
    match std::str::from_utf8(data) {
        Ok(text) => Ok(text),
        Err(error) => {
            let at = error.valid_up_to();
            match data.get(at..at + 3) {
                Some([0xed, second, third])
                    if (0xa0..=0xbf).contains(second) && (0x80..=0xbf).contains(third) =>
                {
                    // An encoded surrogate: valid under `surrogatepass`; the rest must be
                    // valid too for Python to decode, and then the surrogate is in the text.
                    let mut rest = &data[at + 3..];
                    loop {
                        match std::str::from_utf8(rest) {
                            Ok(_) => return Err(DecodeError::LoneSurrogate),
                            Err(error) => {
                                let next = error.valid_up_to();
                                match rest.get(next..next + 3) {
                                    Some([0xed, second, third])
                                        if (0xa0..=0xbf).contains(second)
                                            && (0x80..=0xbf).contains(third) =>
                                    {
                                        rest = &rest[next + 3..];
                                    }
                                    _ => return Err(DecodeError::Invalid),
                                }
                            }
                        }
                    }
                }
                _ => Err(DecodeError::Invalid),
            }
        }
    }
}

/// UTF-16 of the given byte order with `surrogatepass`.
fn decode_utf16(data: &[u8], big_endian: bool) -> Result<String, DecodeError> {
    if !data.len().is_multiple_of(2) {
        return Err(DecodeError::Invalid);
    }
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&bytes| {
            if big_endian {
                u16::from_be_bytes(bytes)
            } else {
                u16::from_le_bytes(bytes)
            }
        })
        .collect();
    let mut points = Vec::with_capacity(units.len());
    for decoded in char::decode_utf16(units.iter().copied()) {
        match decoded {
            Ok(c) => points.push(u32::from(c)),
            Err(error) => points.push(u32::from(error.unpaired_surrogate())),
        }
    }
    from_code_points(points)
}

/// UTF-32 of the given byte order with `surrogatepass`.
fn decode_utf32(data: &[u8], big_endian: bool) -> Result<String, DecodeError> {
    if !data.len().is_multiple_of(4) {
        return Err(DecodeError::Invalid);
    }
    from_code_points(data.as_chunks::<4>().0.iter().map(|&bytes| {
        if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    }))
}

/// `data.decode(json.detect_encoding(data), "surrogatepass")`.
///
/// # Errors
///
/// See [`DecodeError`].
pub fn decode_json_bytes(data: &[u8]) -> Result<String, DecodeError> {
    decoded_text(data).map(std::borrow::Cow::into_owned)
}

// Most JSON is UTF-8. Borrow the request bytes until a decoding error needs
// its own copy of the document or a different encoding needs transcoding.
fn decoded_text(data: &[u8]) -> Result<std::borrow::Cow<'_, str>, DecodeError> {
    use std::borrow::Cow;
    match detect_encoding(data) {
        "utf-32" => match data {
            [0x00, 0x00, 0xfe, 0xff, rest @ ..] => decode_utf32(rest, true),
            [_, _, _, _, rest @ ..] => decode_utf32(rest, false),
            _ => Err(DecodeError::Invalid),
        },
        "utf-16" => match data {
            [0xfe, 0xff, rest @ ..] => decode_utf16(rest, true),
            [_, _, rest @ ..] => decode_utf16(rest, false),
            _ => Err(DecodeError::Invalid),
        },
        "utf-8-sig" => return decode_utf8(data.get(3..).unwrap_or_default()).map(Cow::Borrowed),
        "utf-16-be" => decode_utf16(data, true),
        "utf-16-le" => decode_utf16(data, false),
        "utf-32-be" => decode_utf32(data, true),
        "utf-32-le" => decode_utf32(data, false),
        _ => return decode_utf8(data).map(Cow::Borrowed),
    }
    .map(Cow::Owned)
}

/// The failure of `request.json()`.
#[derive(Clone, Debug)]
pub enum JsonError {
    /// `json.JSONDecodeError`: its `msg`, `pos` (a character index) and `str()`.
    Decode {
        /// `e.msg`.
        msg: String,
        /// `e.pos`.
        pos: usize,
        /// `str(e)`.
        text: String,
        /// `e.doc`: the decoded text.
        doc: String,
    },
    /// The bytes do not decode (`UnicodeDecodeError`).
    Unicode,
    /// Another exception of `json.loads` (the `ValueError` of an int of more than 4300
    /// digits, a `RecursionError`): its class and `str()`.
    Other {
        /// The class.
        class: String,
        /// `str(e)`.
        message: String,
    },
    /// The text holds a lone surrogate: not representable in the port.
    LoneSurrogate,
}

/// `json.loads(body)` of bytes (Starlette's `request.json()`).
///
/// # Errors
///
/// See [`JsonError`].
pub fn json_loads(data: &[u8]) -> Result<Value, JsonError> {
    let text = match decoded_text(data) {
        Ok(text) => text,
        Err(DecodeError::Invalid) => return Err(JsonError::Unicode),
        Err(DecodeError::LoneSurrogate) => return Err(JsonError::LoneSurrogate),
    };
    match pyjson::loads(&text) {
        Ok(value) => Ok(value),
        Err(error) if error.class == "LoneSurrogate" => Err(JsonError::LoneSurrogate),
        Err(error) if error.class != "JSONDecodeError" => Err(JsonError::Other {
            class: error.class.to_owned(),
            message: error.message,
        }),
        Err(error) => {
            // `str(JSONDecodeError)` is `"<msg>: line <l> column <c> (char <pos>)"`.
            let (msg, place) = error
                .message
                .rsplit_once(": line ")
                .unwrap_or((error.message.as_str(), ""));
            let pos = place
                .rsplit_once("(char ")
                .and_then(|(_, rest)| rest.trim_end_matches(')').parse().ok())
                .unwrap_or(0);
            Err(JsonError::Decode {
                msg: msg.to_owned(),
                pos,
                text: error.message.clone(),
                doc: text.into_owned(),
            })
        }
    }
}

/// The body of a request for an operation with a body parameter, as FastAPI reads it;
/// `endpoint` is `"<METHOD> <path>"` of the route for the text of a validation error.
///
/// # Errors
///
/// The 422 of malformed JSON (`json_invalid`), the 400 of bytes that do not decode and of
/// every other failure of the parser, and an unexpected exception for a lone surrogate
/// (not ported).
pub fn read_body(request: &Request, endpoint: &str) -> Result<Body, Raised> {
    if request.body.is_empty() {
        return Ok(Body::Undefined);
    }
    let json = match request.header("content-type") {
        // `strict_content_type`: no content type, no JSON.
        None => false,
        Some(value) if value.is_empty() => false,
        Some(value) => is_json_content_type(&value),
    };
    if !json {
        return Ok(Body::Bytes(request.body.clone()));
    }
    match json_loads(&request.body) {
        Ok(value) => Ok(Body::Json(value)),
        Err(JsonError::Decode { msg, pos, .. }) => {
            let pos = i64::try_from(pos).unwrap_or(i64::MAX);
            let error = Dict::from_str_pairs(vec![
                ("type".to_owned(), Value::Str("json_invalid".to_owned())),
                (
                    "loc".to_owned(),
                    Value::Tuple(vec![Value::Str("body".to_owned()), Value::from(pos)]),
                ),
                ("msg".to_owned(), Value::Str("JSON decode error".to_owned())),
                ("input".to_owned(), Value::Dict(Dict::new())),
                (
                    "ctx".to_owned(),
                    Value::Dict(Dict::from_str_pairs(vec![(
                        "error".to_owned(),
                        Value::Str(msg),
                    )])),
                ),
            ]);
            Err(RequestValidationError::new(vec![Value::Dict(error)], endpoint).into())
        }
        Err(JsonError::Unicode | JsonError::Other { .. }) => {
            // Every failure but `JSONDecodeError` (`fastapi/routing.py`, `except
            // Exception`): `starlette.exceptions.HTTPException`, not FastAPI's:
            // Starlette's handler answers it, not the EOS handler of
            // `fastapi.HTTPException`.
            let mut error = StarletteHttpException::new(400);
            "There was an error parsing the body".clone_into(&mut error.detail);
            Err(error.into())
        }
        Err(JsonError::LoneSurrogate) => Err(Raised::other(
            "NotImplementedError",
            "a JSON body with a lone surrogate (surrogatepass) is not ported",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::{DecodeError, content_type, decode_json_bytes, is_json_content_type};

    #[test]
    fn content_types_as_email_message_reads_them() {
        assert_eq!(
            content_type("application/json; charset=utf-8"),
            "application/json"
        );
        assert_eq!(content_type(" Application/JSON ;x"), "application/json");
        assert_eq!(content_type("application/json/x"), "text/plain");
        assert_eq!(content_type("json"), "text/plain");
        assert!(is_json_content_type("application/vnd.eos+json"));
        assert!(!is_json_content_type("application/json-seq"));
        assert!(!is_json_content_type("text/json"));
    }

    #[test]
    fn bytes_decode_by_detected_encoding() {
        let text = "{\"a\":\"\u{e4}\"}";
        let utf16le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let utf16be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(decode_json_bytes(&utf16le).as_deref(), Ok(text));
        assert_eq!(decode_json_bytes(&utf16be).as_deref(), Ok(text));
        let mut bom = vec![0xff, 0xfe];
        bom.extend_from_slice(&utf16le);
        assert_eq!(decode_json_bytes(&bom).as_deref(), Ok(text));
        assert_eq!(decode_json_bytes(b"\xef\xbb\xbf{}").as_deref(), Ok("{}"));
        assert_eq!(decode_json_bytes(b"\xff"), Err(DecodeError::Invalid));
        assert_eq!(
            decode_json_bytes(b"\"\xed\xa0\x80\""),
            Err(DecodeError::LoneSurrogate)
        );
    }
}
