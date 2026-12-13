//! Replays `requests/client/prepare_request` and `requests/client/hierarchy` of
//! `parity/targets/requestsclient.py`: the request requests builds, and the class
//! hierarchy of its exceptions.

mod common;

use eos_parity::{Case, Error, Report, Value as Golden};
use eos_requests::{Class, prepare_request};

#[test]
fn prepare_request_builds_url_headers_and_body() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("requests/client/prepare_request")?.calls {
        let arguments = common::arguments(call.arg("options")?)?;
        let outcome = prepare_request(
            call.arg("method")?.as_str()?,
            call.arg("url")?.as_str()?,
            &arguments,
        )
        .and_then(|prepared| {
            Ok(Golden::map([
                ("method", Golden::from(prepared.method.as_str())),
                ("url", Golden::from(prepared.url.as_str())),
                ("path_url", Golden::from(prepared.path_url()?)),
                ("headers", common::pairs(prepared.headers.items())),
                ("body", common::optional_bytes(prepared.body.as_deref())),
            ]))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

const CLASSES: [(&str, Class); 24] = [
    ("RequestException", Class::RequestException),
    ("ConnectionError", Class::ConnectionError),
    ("Timeout", Class::Timeout),
    ("ConnectTimeout", Class::ConnectTimeout),
    ("ReadTimeout", Class::ReadTimeout),
    ("HTTPError", Class::HttpError),
    ("TooManyRedirects", Class::TooManyRedirects),
    ("InvalidURL", Class::InvalidUrl),
    ("MissingSchema", Class::MissingSchema),
    ("InvalidSchema", Class::InvalidSchema),
    ("InvalidHeader", Class::InvalidHeader),
    ("InvalidJSONError", Class::InvalidJsonError),
    ("JSONDecodeError", Class::JsonDecodeError),
    ("ChunkedEncodingError", Class::ChunkedEncodingError),
    ("ContentDecodingError", Class::ContentDecodingError),
    ("SSLError", Class::SslError),
    ("URLError", Class::UrlError),
    ("urllib.HTTPError", Class::UrllibHttpError),
    ("ValueError", Class::ValueError),
    ("OSError", Class::OsError),
    ("UnicodeError", Class::UnicodeEncodeError),
    ("TimeoutError", Class::TimeoutError),
    ("RuntimeError", Class::RuntimeError),
    ("TypeError", Class::TypeError),
];

#[test]
fn hierarchy_of_the_exception_classes() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("requests/client/hierarchy")?.calls {
        // `UnicodeError` stands for its subclass `UnicodeEncodeError`, whose bases among
        // the classes are `ValueError` and `UnicodeError`.
        let names: Vec<&str> = CLASSES.iter().map(|(name, _)| *name).collect();
        let actual = Golden::map(CLASSES.iter().map(|(name, class)| {
            let bases = class
                .bases()
                .iter()
                .copied()
                .filter(|base| names.contains(base));
            (*name, Golden::list(bases.map(Golden::from)))
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
