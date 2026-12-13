//! Replays `requests/client/response_text`, `requests/client/encoding_from_headers` and
//! `requests/client/apparent_encoding` of `parity/targets/requestsclient.py`: `text` and
//! `json()` of a response, and the encoding requests takes from the headers.

mod common;

use eos_parity::{Error, Value as Golden};
use eos_requests::response::get_encoding_from_headers;
use eos_requests::{Headers, PreparedRequest, Response};

fn response(content: &[u8], encoding: Option<String>) -> Response {
    Response {
        status_code: 200,
        reason: String::new(),
        headers: Headers::new(),
        url: String::new(),
        encoding,
        content: content.to_vec(),
        history: Vec::new(),
        request: PreparedRequest {
            method: "GET".to_owned(),
            url: String::new(),
            headers: Headers::new(),
            body: None,
        },
    }
}

/// The entries whose content needs `charset_normalizer` beyond printable ASCII and UTF-8
/// text (UTF-8 with a BOM, UTF-16, UTF-32, invalid UTF-8).
const TEXT_REFUSED: [&str; 11] = [
    "json utf-8 BOM: text",
    "json utf-16 BOM: text",
    "json utf-16-le: text",
    "json utf-16-be: text",
    "json utf-32 BOM: text",
    "json utf-32-le: text",
    "json utf-32-be: text",
    "json utf-16-le odd length: text",
    "json utf-16-le odd length: json",
    "json invalid utf-8 ascii rest: text",
    "json invalid utf-8 ascii rest: json",
];

#[test]
fn text_and_json_of_contents() -> Result<(), Error> {
    common::replay_entries("requests/client/response_text", &TEXT_REFUSED, |call| {
        let encoding = match call.arg("encoding")? {
            Golden::Null => None,
            other => Some(other.as_str()?.to_owned()),
        };
        let response = response(call.arg("content")?.as_bytes()?, encoding);
        Ok(vec![
            (
                "text",
                common::attempt(response.text().map(Golden::from), &common::same),
            ),
            (
                "json",
                common::attempt(response.json().map(|v| common::from_py(&v)), &common::same),
            ),
        ])
    })
}

#[test]
fn encoding_from_content_type() -> Result<(), Error> {
    common::replay("requests/client/encoding_from_headers", &[], |call| {
        let mut headers = Headers::new();
        if let Golden::Str(content_type) = call.arg("content_type")? {
            headers.set("Content-Type".to_owned(), content_type.clone());
        }
        Ok(Ok(
            get_encoding_from_headers(&headers).map_or(Golden::Null, Golden::from)
        ))
    })
}

#[test]
fn apparent_encoding_of_ascii() -> Result<(), Error> {
    common::replay("requests/client/apparent_encoding", &[], |call| {
        let response = response(call.arg("content")?.as_bytes()?, None);
        Ok(response
            .apparent_encoding()
            .map(Golden::from)
            .map_err(|e| e.message().to_owned()))
    })
}

#[test]
fn codec_registry_lookup() -> Result<(), Error> {
    use eos_requests::codecs::{Lookup, lookup};
    common::replay("requests/client/codec_lookup", &[], |call| {
        let found = lookup(call.arg("name")?.as_str()?).map_err(|e| e.message().to_owned());
        Ok(found.map(|found| match found {
            Lookup::Text(codec) => Golden::map([
                ("name", Golden::from(codec.name)),
                ("text", Golden::Bool(true)),
            ]),
            Lookup::NotText(name) => {
                Golden::map([("name", Golden::from(name)), ("text", Golden::Bool(false))])
            }
            Lookup::Unknown => Golden::Null,
        }))
    })
}
