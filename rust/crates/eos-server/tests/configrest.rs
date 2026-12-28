//! Replay Python REST exchanges on the real router and configuration worker.
//! The service uses a fresh directory, local providers and a fixed backup clock.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use std::path::Path;
use std::sync::Arc;

use eos_config::config::ConfigEos;
use eos_http::app::HandlerResult;
use eos_http::eosredirect::{ServerSettings, SettingsSource};
use eos_http::eosroutes::RouteRow;
use eos_http::log::MemoryLog;
use eos_http::request::Request;
use eos_pydantic::value::{Dict, Value};
use eos_server::configrest;
use eos_server::worker::{Service, Worker};
use serde_json::Value as Json;

struct Configuration {
    config: ConfigEos,
    _world: support::World,
}

impl Service for Configuration {
    fn health(&self) -> eos_server::worker::Probe {
        Arc::new(|| {
            eos_server::admin::health(
                std::process::id(),
                support::STAMP,
                support::VERSION,
                None,
                None,
            )
        })
    }
    fn handle(&mut self, row: &'static RouteRow, request: Request) -> HandlerResult {
        configrest::handle(row, request, &mut self.config)
    }
}

/// The entity tags the server sent, for the placeholders `@EOS_PARITY_ETAG_<n>@` of a case
/// (`EntityTags` of `parity/rest/format.py`).
#[derive(Default)]
struct Tags(Vec<String>);

impl Tags {
    fn token(number: usize) -> String {
        format!("\"@EOS_PARITY_ETAG_{number}@\"")
    }

    /// The quoted tag of a response as its placeholder.
    fn shown(&mut self, tag: &str) -> String {
        let index = self.0.iter().position(|sent| sent == tag);
        Self::token(index.map_or_else(
            || {
                self.0.push(tag.to_owned());
                self.0.len()
            },
            |index| index + 1,
        ))
    }

    fn expanded(&self, text: &str) -> String {
        self.0
            .iter()
            .enumerate()
            .fold(text.to_owned(), |text, (index, tag)| {
                text.replace(&Self::token(index + 1), tag)
            })
    }
}

fn etag<'a>(headers: impl Iterator<Item = (&'a str, &'a str)>) -> Option<String> {
    headers
        .filter(|(name, _)| *name == "etag")
        .map(|(_, value)| value.to_owned())
        .next()
}

fn request(input: &Json, tags: &Tags) -> Request {
    let target = input["target"].as_str().unwrap();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Request {
        method: input["method"].as_str().unwrap().into(),
        scheme: "http".into(),
        path: path.into(),
        raw_path: path.as_bytes().into(),
        query_string: query.as_bytes().into(),
        headers: input["headers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| {
                (
                    h[0].as_str().unwrap().to_ascii_lowercase().into_bytes(),
                    tags.expanded(h[1].as_str().unwrap()).into_bytes(),
                )
            })
            .collect(),
        body: input["body"]["text"].as_str().unwrap().as_bytes().into(),
        ..Request::default()
    }
}

fn compare(path: &str, expected: &Json, actual: &Json, differences: &mut Vec<String>) {
    if expected == actual {
        return;
    }
    match (expected, actual) {
        (Json::Object(want), Json::Object(got)) => {
            for (key, value) in want {
                let child = format!("{path}/{key}");
                if let Some(found) = got.get(key) {
                    compare(&child, value, found, differences);
                } else {
                    differences.push(format!("{child} missing"));
                }
            }
            for key in got.keys().filter(|key| !want.contains_key(*key)) {
                differences.push(format!("{path}/{key} unexpected"));
            }
        }
        _ => differences.push(format!("{path} differs")),
    }
}

async fn replay(name: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../parity/rest/golden")
        .join(format!("{name}.json"));
    let case: Json = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let world = support::World::new("configrest");
    let root = world.text.clone();
    for (name, content) in case["startup"]["files"].as_object().unwrap() {
        let content = content["text"].as_str().unwrap();
        std::fs::write(
            world.root.join(name),
            content.replace("@EOS_PARITY_ROOT@", &root),
        )
        .unwrap();
    }
    let environment = case["setup"]["environment"].as_object().unwrap().clone();
    let worker = Worker::start(move || {
        let mut environ = vec![
            ("EOS_DIR".into(), world.text.clone()),
            ("EOS_CONFIG_DIR".into(), world.text.clone()),
        ];
        environ.extend(
            environment
                .into_iter()
                .map(|(key, value)| (key, value.as_str().unwrap().to_owned())),
        );
        let cli = Dict::from_str_pairs(vec![(
            "server".into(),
            Value::Dict(Dict::from_str_pairs(vec![(
                "reload".into(),
                Value::Bool(false),
            )])),
        )]);
        let config = world.config(environ, cli, &Dict::new()).unwrap();
        Ok(Configuration {
            config,
            _world: world,
        })
    })
    .await
    .unwrap();
    let settings: SettingsSource =
        Arc::new(|| ServerSettings::defaults(Arc::new(|| "127.0.0.1".into())));
    let app = worker
        .app(Arc::new(MemoryLog::default()), &settings, None)
        .unwrap();
    let mut differences = Vec::new();
    let mut tags = Tags::default();
    for (index, exchange) in case["exchanges"].as_array().unwrap().iter().enumerate() {
        let req = request(&exchange["request"], &tags);
        if !req.path.starts_with("/v1/config") {
            continue;
        }
        let label = format!("{name} #{index} {} {}", req.method, req.path);
        let response = app.handle(req).await;
        let expected = &exchange["response"];
        if expected["status"] != response.status {
            differences.push(format!(
                "{label} status {} wanted {}",
                response.status, expected["status"]
            ));
            continue;
        }
        let sent = etag(
            response
                .headers
                .iter()
                .map(|(name, value)| (name.as_str(), std::str::from_utf8(value).unwrap())),
        )
        .map(|tag| tags.shown(&tag));
        let recorded = etag(
            expected["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| (h[0].as_str().unwrap(), h[1].as_str().unwrap())),
        );
        if sent != recorded {
            differences.push(format!("{label} tag {sent:?} wanted {recorded:?}"));
        }
        let actual: Json = serde_json::from_str(
            &String::from_utf8(response.body)
                .unwrap()
                .replace(&root, "@EOS_PARITY_ROOT@"),
        )
        .unwrap();
        let wanted: Json = serde_json::from_str(&support::native_config(
            expected["body"]["text"].as_str().unwrap(),
        ))
        .unwrap();
        compare(&label, &wanted, &actual, &mut differences);
    }
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

#[tokio::test(flavor = "current_thread")]
async fn configuration_lifecycle() {
    replay("a/config").await;
}

#[tokio::test(flavor = "current_thread")]
async fn conditional_changes() {
    replay("c/conditional").await;
}

#[tokio::test(flavor = "current_thread")]
async fn refused_changes_and_backups() {
    replay("c/refused").await;
}

#[tokio::test(flavor = "current_thread")]
async fn replaced_groups() {
    replay("c/groups").await;
}

#[tokio::test(flavor = "current_thread")]
async fn file_with_invalid_values() {
    replay("c/invalid_file").await;
}

#[tokio::test(flavor = "current_thread")]
async fn validation() {
    replay("b/config").await;
}

#[tokio::test(flavor = "current_thread")]
async fn masked_fields() {
    replay("c/secrets").await;
}
