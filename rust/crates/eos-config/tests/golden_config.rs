//! Replays the golden cases of `parity/targets/configeos.py`: sessions of `ConfigEOS` in a
//! temporary folder, and the migration functions.

mod support;

use std::path::Path;

use eos_config::config::ConfigEos;
use eos_config::configmigrate;
use eos_config::error::{Error as ConfigError, class_of};
use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_parity::{Call, Case, Error, Report, Value as Golden, compare_identical};
use eos_pydantic::value::{Dict, Value};
use support::World;

/// An error of the configuration as the exception the recording holds.
struct Exc(ConfigError);

impl std::fmt::Display for Exc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl eos_numeric::PyException for Exc {
    fn class_name(&self) -> &'static str {
        eos_coremodel::error::class_name(class_of(&self.0))
    }
}

/// A golden value as a value of the models.
fn decode(golden: &Golden) -> Value {
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(flag) => Value::Bool(*flag),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::from(text.as_str()),
        Golden::List(items) => Value::List(items.iter().map(decode).collect()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter().map(|(k, v)| (k.clone(), decode(v))).collect(),
        )),
        other => panic!("no value of the configuration: {}", other.describe()),
    }
}

fn dict(golden: &Golden) -> Dict {
    match decode(golden) {
        Value::Dict(dict) => dict,
        other => panic!("not a dict: {}", other.repr()),
    }
}

/// `json.dumps(value)`.
fn dumps(value: &Value) -> String {
    pyjson::dumps(value, &DumpsOptions::default()).expect("JSON")
}

/// `["raised", class, message]`.
fn raised(world: &World, error: &ConfigError) -> Golden {
    Golden::List(vec![
        Golden::Str("raised".into()),
        Golden::Str(class_of(error).to_owned()),
        Golden::Str(world.rooted_out(&error.to_string())),
    ])
}

/// The runtime settings as the recording writes them: a model as its fields without the
/// computed ones and its class as `__model__`.
fn plain(value: &Value) -> Value {
    match value {
        Value::Model(instance) => {
            let options = eos_pydantic::serialize::DumpOptions {
                exclude_computed_fields: true,
                ..eos_pydantic::serialize::DumpOptions::default()
            };
            let mut pairs = vec![(
                "__model__".to_owned(),
                Value::from(instance.class.name.as_str()),
            )];
            if let Ok(Value::Dict(fields)) =
                eos_pydantic::serialize::model_dump_json_mode(value, &options)
            {
                pairs.extend(fields.into_pairs().into_iter().map(|(k, v)| (k.str(), v)));
            }
            Value::Dict(Dict::from_str_pairs(pairs))
        }
        Value::Dict(dict) => Value::Dict(Dict::from_str_pairs(
            dict.iter().map(|(k, v)| (k.str(), plain(v))).collect(),
        )),
        Value::List(items) => Value::List(items.iter().map(plain).collect()),
        other => eos_pydantic::serialize::to_jsonable_python(other).unwrap_or(Value::None),
    }
}

fn listdir(root: &Path) -> Golden {
    let mut names = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(folder) = stack.pop() {
        for entry in std::fs::read_dir(&folder).expect("a folder").flatten() {
            let path = entry.path();
            let name = path
                .strip_prefix(root)
                .expect("below the root")
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                stack.push(path.clone());
            }
            names.push(name);
        }
    }
    names.sort();
    Golden::List(names.into_iter().map(Golden::Str).collect())
}

fn write(world: &World, name: &str, text: &str) {
    let path = world.root.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("a folder");
    }
    std::fs::write(&path, world.rooted_in(text)).expect("a file");
    let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_758_010_830);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .expect("the file");
    file.set_times(
        std::fs::FileTimes::new()
            .set_accessed(time)
            .set_modified(time),
    )
    .expect("its times");
}

fn json_text(world: &World, value: &Value) -> Golden {
    Golden::Str(world.rooted_out(&dumps(value)))
}

/// WAITING (eos-timewindow-model, pandas dates): the fields the base crates leave out
/// (`eos_providersettings::DATE_FIELDS_WAITING`, the time windows and dates of
/// `eos-devsettings`). Python writes them, the port cannot.
const WAITING_FIELDS: &[&str] = &[
    "elecprice_marketprice_amt_kwh",
    "consumption_amt_kwh",
    "consumption_percent_amt",
    "feedin_amt_kwh",
    "feedin_percent_amt",
    "feed_in_tariff_amt_kwh",
    "ignore_windows",
    "capacity_estimate",
    "time_windows",
    "cycle_time_windows",
    "reserve_soc_time_windows",
    "min_soc_deadline_datetime",
    "charge_start_datetime",
    "earliest_start_datetime",
    "deadline_datetime",
];

/// Whether the value holds a field of [`WAITING_FIELDS`].
fn holds_waiting(value: &Value) -> bool {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::Dict(dict) => {
                for (key, item) in dict.iter() {
                    if WAITING_FIELDS.contains(&key.str().as_str()) {
                        return true;
                    }
                    stack.push(item);
                }
            }
            Value::List(items) => stack.extend(items.iter()),
            _ => {}
        }
    }
    false
}

/// The value without the [`WAITING_FIELDS`] and without empty dicts: the port leaves a
/// dict empty where Python has a waiting field in it, so that empty dicts cannot be
/// compared in such a result.
fn without_waiting(value: &Value) -> Option<Value> {
    match value {
        Value::Dict(dict) => {
            let mut kept = Dict::new();
            for (key, item) in dict.iter() {
                if WAITING_FIELDS.contains(&key.str().as_str()) {
                    continue;
                }
                if let Some(item) = without_waiting(item) {
                    kept.insert(key.clone(), item);
                }
            }
            (!kept.is_empty()).then_some(Value::Dict(kept))
        }
        Value::List(items) => Some(Value::List(
            items.iter().filter_map(without_waiting).collect(),
        )),
        other => Some(other.clone()),
    }
}

/// A JSON text of a result as its data, where it is a dict or a list.
fn json_data(golden: &Golden) -> Option<Value> {
    let text = golden.as_str().ok()?;
    match pyjson::loads(text) {
        Ok(value @ (Value::Dict(_) | Value::List(_))) => Some(value),
        _ => None,
    }
}

/// Whether a result holds a JSON text with a field of [`WAITING_FIELDS`].
fn golden_holds_waiting(golden: &Golden) -> bool {
    match golden {
        Golden::List(items) => items.iter().any(golden_holds_waiting),
        Golden::Map(map) => map.iter().any(|(_, item)| golden_holds_waiting(item)),
        other => json_data(other).is_some_and(|value| holds_waiting(&value)),
    }
}

/// A result with its JSON texts decoded, without the [`WAITING_FIELDS`] and empty dicts.
fn golden_without_waiting(golden: &Golden) -> Golden {
    if let Golden::List(items) = golden {
        return Golden::List(items.iter().map(golden_without_waiting).collect());
    }
    if let Golden::Map(map) = golden {
        return Golden::map(
            map.iter()
                .map(|(key, item)| (key.clone(), golden_without_waiting(item))),
        );
    }
    match json_data(golden) {
        Some(value) => Golden::map([(
            "json",
            encode(&without_waiting(&value).unwrap_or(Value::Dict(Dict::new()))),
        )]),
        None => golden.clone(),
    }
}

/// Compares a result with the recorded one; where the recorded one holds a field of
/// [`WAITING_FIELDS`], both without these fields and empty dicts (the call ticked off).
fn compare_waiting(report: &mut Report, call: &Call, actual: Result<Golden, Exc>) {
    if let (Some(expected), Ok(actual)) = (call.result(), &actual)
        && golden_holds_waiting(expected)
    {
        report.add(compare_identical(
            &format!("{} result without the waiting fields", call.place()),
            &golden_without_waiting(expected),
            &golden_without_waiting(actual),
        ));
        call.skip("WAITING (eos-timewindow-model): compared without the time-window fields");
        return;
    }
    report.add(call.compare_outcome(actual));
}

/// One step of a session.
fn step(
    world: &World,
    config: &mut Option<ConfigEos>,
    environ: &[(String, String)],
    cli: &mut Option<Dict>,
    step: &[Golden],
) -> Result<Golden, ConfigError> {
    let op = step[0].as_str().expect("an operation");
    let arg = |i: usize| &step[i];
    let str_arg = |i: usize| step[i].as_str().expect("a str");
    if op == "new" {
        *config = None;
        let made = world.config(
            environ.to_vec(),
            cli.clone().unwrap_or_default(),
            &dict(arg(1)),
        )?;
        let generation = made.settings_generation();
        let cli_text = made
            .source_settings()
            .iter()
            .find(|(n, _)| n == "cli")
            .map(|(_, s)| dumps(&Value::Dict(s.clone())))
            .unwrap_or_else(|| "null".into());
        *config = Some(made);
        return Ok(Golden::map([
            ("cli", Golden::Str(cli_text)),
            (
                "generation",
                Golden::Int(i64::try_from(generation).expect("small")),
            ),
        ]));
    }
    if op == "write" {
        write(world, str_arg(1), str_arg(2));
        return Ok(Golden::Null);
    }
    if op == "listdir" {
        return Ok(listdir(&world.root));
    }
    if op == "file" {
        let path = world.root.join(str_arg(1));
        return Ok(if path.is_file() {
            Golden::Str(world.rooted_out(&std::fs::read_to_string(path).expect("text")))
        } else {
            Golden::Null
        });
    }
    let Some(config) = config.as_mut() else {
        // The recording's `cfg` is `None` after a `new` that raised.
        let attribute = match op {
            "dump" => return Ok(Golden::Str("null".into())),
            "config_json" => "to_config_json",
            "settings_data" => "_settings_data",
            "state" => "general",
            "get" => "get_nested_value",
            "set" => "set_nested_value",
            "merge" => "merge_settings_from_dict",
            "merge_settings" => "merge_settings",
            "reset" => "reset_settings",
            "save" => "to_config_file",
            "revert" => "revert_settings",
            "backups" => "list_backups",
            other => other,
        };
        return Err(eos_config::error::raised(
            "AttributeError",
            format!("'NoneType' object has no attribute '{attribute}'"),
        ));
    };
    Ok(match op {
        "config_json" => Golden::Str(world.rooted_out(&config.to_config_json()?)),
        "settings_data" => json_text(
            world,
            &configmigrate::settings_json_data(config.instance())?,
        ),
        "dump" => json_text(world, &config.to_json_data()?),
        "state" => Golden::map([
            ("load_error", Golden::Bool(config.load_error().is_some())),
            (
                "planning_block",
                config
                    .planning_block()
                    .map_or(Golden::Null, |b| Golden::Str(b.to_owned())),
            ),
            (
                "generation",
                Golden::Int(i64::try_from(config.settings_generation()).expect("small")),
            ),
            (
                "runtime",
                Golden::Str(world.rooted_out(&dumps(&plain(config.runtime_settings())))),
            ),
            (
                "config_file_path",
                Golden::Str(
                    world.rooted_out(
                        &config
                            .config_file_path()
                            .map_or_else(|| "None".to_owned(), |p| p.text),
                    ),
                ),
            ),
        ]),
        "get" => {
            let value = config.get_nested_value(str_arg(1))?;
            json_text(world, &config.value_json_data(&value)?)
        }
        "set" => {
            config.set_nested_value(str_arg(1), &decode(arg(2)))?;
            Golden::Null
        }
        "merge" => {
            config.merge_settings_from_dict(&dict(arg(1)))?;
            Golden::Null
        }
        "merge_settings" => {
            let settings = eos_settings::settings::construct(
                &config.classes().settings_eos,
                &eos_settings::settings::InitArgs {
                    values: dict(arg(1)),
                    ..Default::default()
                },
                eos_settings::settings::Inputs {
                    environ,
                    cwd: config.cwd(),
                },
            )
            .map_err(eos_config::error::from_settings)?
            .into_inner();
            config.merge_settings(&settings)?;
            Golden::Null
        }
        "reset" => {
            config.reset_settings()?;
            Golden::Null
        }
        "update" => {
            config.update()?;
            Golden::Null
        }
        "save" => {
            config.to_config_file()?;
            Golden::Null
        }
        "autosave" => {
            config.autosave()?;
            Golden::Null
        }
        "revert" => {
            config.revert_settings(str_arg(1))?;
            Golden::Null
        }
        "backups" => {
            let backups = config.list_backups()?;
            let mut pairs: Vec<(Value, Value)> = backups.into_pairs();
            pairs.sort_by_key(|(k, _)| k.str());
            let mut sorted = Dict::new();
            for (k, v) in pairs {
                sorted.insert(k, v);
            }
            Golden::Str(dumps(&Value::Dict(sorted)))
        }
        other => panic!("unknown step {other}"),
    })
}

/// The command line of a session: what the recording's `new` read from `argv`.
fn cli_of(call: &Call) -> Option<Dict> {
    let result = call.result()?.as_list().ok()?;
    let first = result.first()?.as_map().ok()?;
    let text = first.get("cli")?.as_str().ok()?;
    match pyjson::loads(text).ok()? {
        Value::Dict(dict) => Some(dict),
        _ => None,
    }
}

fn session(call: &Call) -> Result<Golden, Error> {
    let world = World::new("session");
    let environ: Vec<(String, String)> = call
        .arg("environ")?
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list().expect("a pair");
            (
                pair[0].as_str().expect("a name").to_owned(),
                world.rooted_in(pair[1].as_str().expect("a value")),
            )
        })
        .collect();
    for (name, text) in call.arg("files")?.as_map()?.iter() {
        write(&world, name, text.as_str()?);
    }
    let mut cli = cli_of(call);
    let mut config = None;
    let mut results = Vec::new();
    for item in call.arg("steps")?.as_list()? {
        let item = item.as_list()?;
        let result = step(&world, &mut config, &environ, &mut cli, item)
            .unwrap_or_else(|error| raised(&world, &error));
        results.push(result);
    }
    Ok(Golden::List(results))
}

/// Replays the sessions of a case.
fn sessions(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let actual = session(call)?;
        compare_waiting(&mut report, call, Ok(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn config_session() -> Result<(), Error> {
    sessions("config/eos/config_session")
}

#[test]
fn nested_value() -> Result<(), Error> {
    sessions("config/eos/nested_value")
}

#[test]
fn environment() -> Result<(), Error> {
    sessions("config/eos/environment")
}

#[test]
fn migrate_file_data() -> Result<(), Error> {
    let world = World::new("migrate");
    let config = world
        .config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .expect("a configuration");
    let mut report = Report::new();
    for call in &Case::load("config/migrate/migrate_file_data")?.calls {
        let data = decode(call.arg("config_data")?);
        let result = configmigrate::migrate_file_data(config.classes(), &data, support::VERSION);
        compare_waiting(
            &mut report,
            call,
            result.map(|v| Golden::Str(dumps(&v))).map_err(Exc),
        );
    }
    report.finish();
    Ok(())
}

/// A golden value of JSON data as a value.
fn golden_json(golden: &Golden) -> Value {
    decode(golden)
}

/// The JSON data of a value as a golden value.
fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(flag) => Golden::Bool(*flag),
        Value::Int(int) => Golden::Int(int.as_i64().expect("small")),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::List(items) => Golden::List(items.iter().map(encode).collect()),
        Value::Dict(dict) => Golden::map(dict.iter().map(|(k, v)| (k.str(), encode(v)))),
        other => panic!("no JSON: {}", other.repr()),
    }
}

#[test]
fn remove_empty() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("config/migrate/remove_empty")?.calls {
        let actual = encode(&configmigrate::remove_empty(golden_json(call.arg("obj")?)));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

/// The answer of `parity/rest/golden/a/config.json` to a request, as JSON data with the
/// root folder as `<root>`.
fn rest_body(exchange: &Value) -> Value {
    let text = attr_path(exchange, &["response", "body", "text"])
        .and_then(|v| match v {
            Value::Str(text) => Some(text.replace("@EOS_PARITY_ROOT@", "<root>")),
            _ => None,
        })
        .expect("a response body");
    pyjson::loads(&text).expect("JSON")
}

fn attr_path<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let mut value = value;
    for key in keys {
        match value {
            Value::Dict(dict) => value = dict.get_str(key)?,
            _ => return None,
        }
    }
    Some(value)
}

/// `actual` with `"***"` where the answer has it: the REST layer masks secrets
/// (`server/redact.py`), which is not part of the configuration.
fn masked_like(expected: &Value, actual: &Value) -> Value {
    match (expected, actual) {
        (Value::Str(mask), Value::Str(_)) if mask == "***" => Value::from("***"),
        (Value::Dict(expected), Value::Dict(actual)) => {
            let mut out = Dict::new();
            for (key, item) in actual.iter() {
                let item = match expected.get(key) {
                    Some(expected) => masked_like(expected, item),
                    None => item.clone(),
                };
                out.insert(key.clone(), item);
            }
            Value::Dict(out)
        }
        (Value::List(expected), Value::List(actual)) => Value::List(
            actual
                .iter()
                .enumerate()
                .map(|(i, item)| match expected.get(i) {
                    Some(expected) => masked_like(expected, item),
                    None => item.clone(),
                })
                .collect(),
        ),
        (_, actual) => actual.clone(),
    }
}

/// The REST case `a/config` (`parity/rest/golden/a/config.json`) through the calls the
/// handlers of `/v1/config` make: the default dump (`GET /v1/config`) and its changes by
/// the writes, the save, the reset and the revert to a backup that does not exist.
#[test]
fn rest_config_answers() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../parity/rest/golden/a/config.json");
    let case = pyjson::loads(&std::fs::read_to_string(path).expect("the REST case")).expect("JSON");
    let start = attr_path(&case, &["startup", "files", "EOS.config.json", "text"])
        .and_then(|v| match v {
            Value::Str(text) => Some(text.clone()),
            _ => None,
        })
        .expect("the configuration file");
    let world = World::new("rest");
    write(&world, "EOS.config.json", &start);
    let environ = vec![
        ("EOS_DIR".to_owned(), world.text.clone()),
        ("EOS_CONFIG_DIR".to_owned(), world.text.clone()),
    ];
    // The server reads an empty command line: `server.reload` false.
    let cli = Dict::from_str_pairs(vec![(
        "server".to_owned(),
        Value::Dict(Dict::from_str_pairs(vec![(
            "reload".to_owned(),
            Value::Bool(false),
        )])),
    )]);
    let mut config = world
        .config(environ, cli, &Dict::new())
        .expect("a configuration");
    // The server's logging setup (`core/logging.py`): no console level is INFO.
    config
        .assign("logging", "console_level", Value::from("INFO"))
        .expect("a console level");
    let Some(Value::List(exchanges)) = attr_path(&case, &["exchanges"]) else {
        panic!("no exchanges");
    };
    let mut mismatches = Vec::new();
    for (index, exchange) in exchanges.iter().enumerate() {
        let method = attr_path(exchange, &["request", "method"])
            .expect("a method")
            .str();
        let target = attr_path(exchange, &["request", "target"])
            .expect("a target")
            .str();
        let status = attr_path(exchange, &["response", "status"])
            .expect("a status")
            .repr();
        let request = attr_path(exchange, &["request", "body", "text"]).map(Value::str);
        let request_json = request
            .filter(|t| !t.is_empty())
            .map(|t| pyjson::loads(&t).expect("JSON"));
        let answer: Result<Value, ConfigError> = match (method.as_str(), target.as_str()) {
            ("GET", "/v1/config") => config.to_json_data(),
            ("GET", "/v1/config/backup") => config.list_backups().map(Value::Dict),
            ("PUT", "/v1/config/file") => {
                assert!(config.planning_block().is_none(), "no planning block");
                config.to_config_file().and_then(|()| config.to_json_data())
            }
            ("POST", "/v1/config/reset") => {
                config.reset_settings().and_then(|()| config.to_json_data())
            }
            ("PUT", "/v1/config") => {
                let Some(Value::Dict(update)) = request_json else {
                    panic!("a settings object");
                };
                config
                    .merge_settings_from_dict(&update)
                    .and_then(|()| config.to_json_data())
            }
            ("PUT", target) if target.starts_with("/v1/config/revert?backup_id=") => {
                let id = &target["/v1/config/revert?backup_id=".len()..];
                config
                    .revert_settings(id)
                    .and_then(|()| config.to_json_data())
            }
            ("GET", target) => {
                let key = &target["/v1/config/".len()..];
                config
                    .get_nested_value(key)
                    .and_then(|value| config.value_json_data(&value))
            }
            ("PUT", target) => {
                let key = &target["/v1/config/".len()..];
                config
                    .set_nested_value(key, &request_json.unwrap_or(Value::None))
                    .and_then(|()| config.to_json_data())
            }
            other => panic!("no handler for {other:?}"),
        };
        let what = format!("rest a/config exchange {index} ({method} {target})");
        match answer {
            Ok(answer) => {
                assert_eq!(status, "200", "{what}: Python answered {status}");
                let expected = rest_body(exchange);
                let actual = pyjson::loads(&world.rooted_out(&dumps(&answer))).expect("JSON");
                let actual = masked_like(&expected, &actual);
                let strip =
                    |v: &Value| encode(&without_waiting(v).unwrap_or(Value::Dict(Dict::new())));
                if let Err(mismatch) = compare_identical(&what, &strip(&expected), &strip(&actual))
                {
                    mismatches.push(mismatch.to_string());
                }
            }
            Err(error) => {
                // An exception of a handler is the 500 of the server.
                assert_eq!(status, "500", "{what}: the port raised {error}");
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
