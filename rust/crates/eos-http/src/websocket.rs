//! The answer to a WebSocket upgrade request.
//!
//! uvicorn hands a request whose last `connection` field names `upgrade` and whose
//! `upgrade` field is `websocket` to its WebSocket protocol (`websockets` 17.1, the
//! sans-I/O implementation `websockets_sansio_impl`). The application of EOS has no
//! WebSocket route, so the connection never opens: `ServerProtocol.accept` refuses an
//! invalid handshake with its own answer, and a valid one reaches the router, which closes
//! it (`WebSocketClose`), answered with `403 Forbidden` and an empty body. Both close the
//! connection. The answers carry `websockets`' headers, not uvicorn's (no `server`).
//!
//! The checks of `ServerProtocol.process_request` in their order: the method (`405`,
//! `Allow: GET`), the `Sec-WebSocket-Key` (present once, strict base64 of 16 bytes) and
//! the `Sec-WebSocket-Version` (present once, `13`), then a single `Origin`. Not ported:
//! the grammar of `parse_connection` and `parse_upgrade` (uvicorn's own check lets only
//! requests through whose last fields name `upgrade` and `websocket`), the parsing of
//! `Sec-WebSocket-Extensions` and `Sec-WebSocket-Protocol` and the limits of the
//! request parser of `websockets` (128 header fields, lines of 8 KiB).

use crate::parse::Head;
use crate::status;

/// The answer to a WebSocket upgrade request, `date` the value of the `Date` field.
pub fn answer(head: &Head, date: &str) -> Vec<u8> {
    match check(head) {
        Ok(()) => reject(403, "", &[], date),
        Err(Refusal::Method) => reject(
            405,
            &format!(
                "Failed to open a WebSocket connection: unsupported HTTP method: {}.\n",
                head.method
            ),
            &[("Allow", "GET")],
            date,
        ),
        Err(Refusal::Handshake(text)) => reject(
            400,
            &format!("Failed to open a WebSocket connection: {text}.\n"),
            &[],
            date,
        ),
    }
}

/// Why `accept` refuses.
enum Refusal {
    /// `InvalidMethod`.
    Method,
    /// `InvalidHandshake`: the text of the exception chain.
    Handshake(String),
}

/// `process_request` of `websockets.server.ServerProtocol`.
fn check(head: &Head) -> Result<(), Refusal> {
    if head.method != "GET" {
        return Err(Refusal::Method);
    }
    let key = single(head, b"sec-websocket-key", "Sec-WebSocket-Key")?;
    match strict_base64_len(&key) {
        Ok(16) => {}
        Ok(_) => return Err(Refusal::Handshake(invalid_value("Sec-WebSocket-Key", &key))),
        Err(reason) => {
            return Err(Refusal::Handshake(format!(
                "{}; {reason}",
                invalid_value("Sec-WebSocket-Key", &key)
            )));
        }
    }
    let version = single(head, b"sec-websocket-version", "Sec-WebSocket-Version")?;
    if version != "13" {
        return Err(Refusal::Handshake(invalid_value(
            "Sec-WebSocket-Version",
            &version,
        )));
    }
    let origins = values(head, b"origin");
    if origins.len() > 1 {
        return Err(Refusal::Handshake(
            "invalid Origin header: multiple values".to_owned(),
        ));
    }
    Ok(())
}

/// The values of a field, latin-1 decoded (`websockets.datastructures.Headers`).
fn values(head: &Head, name: &[u8]) -> Vec<String> {
    head.headers
        .iter()
        .filter(|(found, _)| found == name)
        .map(|(_, value)| value.iter().map(|&byte| char::from(byte)).collect())
        .collect()
}

/// `headers[name]`: one value, or `InvalidHeader` (missing, multiple values).
fn single(head: &Head, name: &[u8], display: &str) -> Result<String, Refusal> {
    let mut found = values(head, name);
    match found.len() {
        0 => Err(Refusal::Handshake(format!("missing {display} header"))),
        1 => Ok(found.remove(0)),
        _ => Err(Refusal::Handshake(format!(
            "invalid {display} header: multiple values"
        ))),
    }
}

/// `str(InvalidHeaderValue(name, value))`.
fn invalid_value(name: &str, value: &str) -> String {
    if value.is_empty() {
        format!("empty {name} header")
    } else {
        format!("invalid {name} header: {value}")
    }
}

/// The length of `base64.b64decode(text, validate=True)` (`binascii.a2b_base64` with
/// `strict_mode=True` of CPython 3.13), or the message of its `binascii.Error`, as
/// measured: a `=` after one character of a quad ends the decoding, a `=` at the start of
/// a quad is excess padding, a character after complete padding is excess data, one after
/// incomplete padding discontinuous padding.
fn strict_base64_len(text: &str) -> Result<usize, String> {
    let is_alphabet = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/';
    let bytes = text.as_bytes();
    if bytes.first() == Some(&b'=') {
        return Err("Leading padding not allowed".to_owned());
    }
    let mut quad = 0usize;
    let mut decoded = 0usize;
    let mut pads = 0usize;
    let mut padding_started = false;
    let mut padding_complete = false;
    for &byte in bytes {
        if byte == b'=' {
            match quad {
                0 => return Err("Excess padding not allowed".to_owned()),
                1 => break,
                _ => {}
            }
            padding_started = true;
            pads += 1;
            if quad + pads >= 4 {
                padding_complete = true;
                quad = 0;
                pads = 0;
            }
            continue;
        }
        if !is_alphabet(byte) {
            return Err("Only base64 data is allowed".to_owned());
        }
        if padding_complete {
            return Err("Excess data after padding".to_owned());
        }
        if padding_started {
            return Err("Discontinuous padding not allowed".to_owned());
        }
        if quad > 0 {
            decoded += 1;
        }
        quad = (quad + 1) % 4;
    }
    match quad {
        0 => Ok(decoded),
        1 => Err(format!(
            "Invalid base64-encoded string: number of data characters ({}) cannot be 1 more than a multiple of 4",
            decoded / 3 * 4 + 1
        )),
        _ => Err("Incorrect padding".to_owned()),
    }
}

/// `ServerProtocol.reject(status, text)` as uvicorn sends it: `Date`, `Connection: close`,
/// `Content-Length`, `Content-Type: text/plain; charset=utf-8`, the extra fields, the body.
fn reject(code: u16, text: &str, extra: &[(&str, &str)], date: &str) -> Vec<u8> {
    let mut out = status::status_line(code);
    let mut field = |name: &str, value: &str| {
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    };
    field("Date", date);
    field("Connection", "close");
    field("Content-Length", &text.len().to_string());
    field("Content-Type", "text/plain; charset=utf-8");
    for (name, value) in extra {
        field(name, value);
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(text.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::strict_base64_len;

    #[test]
    fn strict_base64_matches_binascii() {
        // `len(base64.b64decode(text, validate=True))` or `str(binascii.Error)` of
        // Python 3.13.13.
        let one_more = |count: usize| {
            format!(
                "Invalid base64-encoded string: number of data characters ({count}) cannot be 1 more than a multiple of 4"
            )
        };
        let cases: Vec<(&str, Result<usize, String>)> = vec![
            ("dGhlIHNhbXBsZSBub25jZQ==", Ok(16)),
            ("YWJj", Ok(3)),
            ("YWI=", Ok(2)),
            ("", Ok(0)),
            ("YW==", Ok(1)),
            ("YWJ", Err("Incorrect padding".to_owned())),
            ("Y", Err(one_more(1))),
            ("YW!j", Err("Only base64 data is allowed".to_owned())),
            ("=YWJ", Err("Leading padding not allowed".to_owned())),
            ("YWI=YWJj", Err("Excess data after padding".to_owned())),
            ("Y=", Err(one_more(1))),
            ("YW=", Err("Incorrect padding".to_owned())),
            ("YW=j", Err("Discontinuous padding not allowed".to_owned())),
            ("YWJj=", Err("Excess padding not allowed".to_owned())),
            ("YWJj==", Err("Excess padding not allowed".to_owned())),
            ("YWJjY===", Err(one_more(5))),
            ("YW===", Err("Excess padding not allowed".to_owned())),
            ("Y===", Err(one_more(1))),
            ("YWJjYQ", Err("Incorrect padding".to_owned())),
            ("YWJjYQ=", Err("Incorrect padding".to_owned())),
            ("YWJjYQ==", Ok(4)),
            ("YWJjYQ==\n", Err("Only base64 data is allowed".to_owned())),
            ("YWJjYQ== ", Err("Only base64 data is allowed".to_owned())),
            ("YW=I", Err("Discontinuous padding not allowed".to_owned())),
            ("YWI=Y", Err("Excess data after padding".to_owned())),
            ("YWI==", Err("Excess padding not allowed".to_owned())),
            ("YW==YW==", Err("Excess data after padding".to_owned())),
            ("YW==!", Err("Only base64 data is allowed".to_owned())),
            ("Y=Y", Err(one_more(1))),
            ("Y=!", Err(one_more(1))),
            ("YWJjY=YW", Err(one_more(5))),
            ("YW=!x", Err("Only base64 data is allowed".to_owned())),
            ("YW=x!", Err("Discontinuous padding not allowed".to_owned())),
            ("==", Err("Leading padding not allowed".to_owned())),
            ("YWJjYWJj", Ok(6)),
        ];
        for (text, expected) in cases {
            assert_eq!(strict_base64_len(text), expected, "{text:?}");
        }
    }
}
