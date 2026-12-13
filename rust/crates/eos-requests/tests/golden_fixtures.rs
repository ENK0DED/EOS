//! Replays `requests/client/fixture_exchange` of `parity/targets/requestsclient.py`: a call
//! of `requests.request` answered by the fixture harness of the REST cases
//! (`parity/rest/harness.py`), here by [`eos_requests::Fixtures`]. The first calls are the
//! outgoing requests the REST cases recorded, against the fixtures of their case.

mod common;

use std::path::PathBuf;

use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_parity::{Call, Error, Value as Golden};
use eos_pydantic::value::Value;
use eos_requests::{Fixtures, Response};

fn dumps(value: &Value) -> Result<String, Error> {
    pyjson::dumps(value, &DumpsOptions::default()).map_err(|e| Error::Value(e.message))
}

/// The fixtures of the call: those of a REST case, or those of the arguments.
fn fixtures(call: &Call) -> Result<Fixtures, Error> {
    let text = match call.arg("rest_case")? {
        Golden::Null => dumps(&common::to_py(call.arg("fixtures")?))?,
        name => {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../../parity/rest/golden")
                .join(format!("{}.json", name.as_str()?));
            let text = std::fs::read_to_string(&path)
                .map_err(|e| Error::Value(format!("{}: {e}", path.display())))?;
            let case = pyjson::loads(&text).map_err(|e| Error::Value(e.message))?;
            let field = |value: &Value, name: &str| match value {
                Value::Dict(dict) => dict.get(&Value::Str(name.to_owned())).cloned(),
                _ => None,
            };
            let setup = field(&case, "setup").ok_or_else(|| Error::Value("no setup".into()))?;
            let list = field(&setup, "fixtures").unwrap_or(Value::List(Vec::new()));
            dumps(&list)?
        }
    };
    Fixtures::from_json(&text).map_err(|e| Error::Value(e.message().to_owned()))
}

/// What the providers of the REST cases read (`reads == "content"`).
fn content(response: &Response) -> common::Answer {
    let same = |text: &str| text.to_owned();
    Ok(Golden::map([
        ("status_code", Golden::Int(i64::from(response.status_code))),
        ("reason", Golden::from(response.reason.as_str())),
        ("ok", Golden::Bool(response.ok())),
        ("url", Golden::from(response.url.as_str())),
        ("headers", common::headers(response.headers.items(), &same)),
        (
            "encoding",
            response
                .encoding
                .as_deref()
                .map_or(Golden::Null, Golden::from),
        ),
        ("content", Golden::Bytes(response.content.clone())),
        (
            "raise_for_status",
            common::attempt(response.raise_for_status().map(|()| Golden::Null), &same)?,
        ),
        (
            "history",
            Golden::list(response.history.iter().map(|item| {
                Golden::list([
                    Golden::Int(i64::from(item.status_code)),
                    Golden::from(item.url.as_str()),
                ])
            })),
        ),
    ]))
}

fn strings(items: &[String]) -> Golden {
    Golden::list(items.iter().map(|s| Golden::from(s.as_str())))
}

/// `fixture_exchange(rest_case, fixtures, method, url, options, reads)`, as entries.
fn fixture_exchange(call: &Call) -> Result<Vec<(&'static str, common::Answer)>, Error> {
    let transport = fixtures(call)?;
    let arguments = common::arguments(call.arg("options")?)?;
    let reads = call.arg("reads")?.as_str()?;
    let outcome = eos_requests::request(
        &transport,
        call.arg("method")?.as_str()?,
        call.arg("url")?.as_str()?,
        &arguments,
    );
    let same = |text: &str| text.to_owned();
    let outcome = match outcome {
        Ok(response) => if reads == "all" {
            common::response(&response, &same)
        } else {
            content(&response)
        }
        .map(|r| Golden::map([("response", r)])),
        Err(error) if error.class() == eos_requests::Class::Unported => {
            Err(error.message().to_owned())
        }
        Err(error) => Ok(Golden::map([("raised", common::exception(&error, &same))])),
    };
    Ok(vec![
        ("outcome", outcome),
        ("outgoing", Ok(strings(&transport.outgoing()))),
        ("unanswered", Ok(strings(&transport.unanswered()))),
    ])
}

#[test]
fn fixtures_answer_as_the_harness_of_the_rest_cases() -> Result<(), Error> {
    common::replay_entries("requests/client/fixture_exchange", &[], fixture_exchange)
}

#[test]
fn a_fixtures_file_is_read_and_checked() {
    let path =
        std::env::temp_dir().join(format!("eos-requests-fixtures-{}.json", std::process::id()));
    let text = r#"[{"method": "GET", "url": "https://api.example.test/a", "status": 200,
        "headers": [["content-type", "application/json"]], "body": "[1]"},
        {"method": "GET", "url": "https://api.example.test/b", "error": "connection"}]"#;
    std::fs::write(&path, text).expect("a temporary file");
    let read = Fixtures::read(&path);
    let _ = std::fs::remove_file(&path);
    let transport = read.expect("the fixtures");
    let arguments = eos_requests::Arguments::default();
    let response = eos_requests::get(&transport, "https://api.example.test/a?x=1", &arguments)
        .expect("an answer");
    assert_eq!(response.content, b"[1]");
    let error = eos_requests::get(&transport, "https://api.example.test/b", &arguments)
        .expect_err("a failure");
    assert!(error.is_instance("ConnectionError"));
    assert_eq!(
        transport.take_outgoing(),
        [
            "GET https://api.example.test/a?x=1",
            "GET https://api.example.test/b"
        ]
    );
    assert!(transport.outgoing().is_empty());
    for invalid in [
        "{}",
        "[1]",
        r#"[{"method": "GET"}]"#,
        r#"[{"method": "GET", "url": "u", "status": 70000, "headers": [], "body": ""}]"#,
        r#"[{"method": "GET", "url": "u", "status": 200, "headers": [["a"]], "body": ""}]"#,
        "not json",
    ] {
        assert!(Fixtures::from_json(invalid).is_err(), "{invalid}");
    }
    assert!(Fixtures::read(&std::env::temp_dir().join("eos-requests-no-such-file.json")).is_err());
}
