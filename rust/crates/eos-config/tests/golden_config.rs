//! Replays the golden cases of `parity/targets/configeos.py`: sessions of `ConfigEOS` in a
//! temporary folder, and the migration functions.

mod support;

use std::path::Path;

use eos_config::config::ConfigEos;
use eos_config::configmigrate;
use eos_config::error::{Error as ConfigError, class_of};
use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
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
fn plain(config: &ConfigEos, value: &Value) -> Value {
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
            dict.iter()
                .map(|(k, v)| (k.str(), plain(config, v)))
                .collect(),
        )),
        Value::List(items) => Value::List(items.iter().map(|v| plain(config, v)).collect()),
        other => config.value_json_data(other).expect("a JSON value"),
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

/// Sets the mode of a file or folder, given in octal.
fn chmod(path: &Path, mode: &str) {
    use std::os::unix::fs::PermissionsExt;
    let mode = u32::from_str_radix(mode, 8).expect("a mode");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("its mode");
}

fn json_text(world: &World, value: &Value) -> Golden {
    Golden::Str(world.rooted_out(&dumps(value)))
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
    if op == "chmod" {
        chmod(&world.root.join(str_arg(1)), str_arg(2));
        return Ok(Golden::Null);
    }
    if op == "remove" {
        std::fs::remove_file(world.root.join(str_arg(1))).expect("a file");
        return Ok(Golden::Null);
    }
    if op == "link" {
        std::os::unix::fs::symlink(str_arg(2), world.root.join(str_arg(1))).expect("a link");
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
            &configmigrate::settings_file_data(config.instance())?,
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
            ("file_in_use", Golden::Bool(config.file_in_use())),
            (
                "groups",
                Golden::List(
                    config
                        .runtime_groups()
                        .iter()
                        .map(|group| Golden::Str(group.join("/")))
                        .collect(),
                ),
            ),
            (
                "generation",
                Golden::Int(i64::try_from(config.settings_generation()).expect("small")),
            ),
            (
                "runtime",
                Golden::Str(world.rooted_out(&dumps(&plain(config, config.runtime_settings())))),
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

/// Device dates are serialized in the recorder's process timezone.
fn recorded_time<T>(f: impl FnOnce() -> T) -> T {
    use eos_time::context::{Clock, Context, Environ, with_context};
    let ctx = Context::new(
        eos_time::tzdb::TzSource::System,
        Environ::tz("UTC"),
        Clock::System,
    );
    with_context(ctx, f)
}

/// Replays the sessions of a case.
fn sessions(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let actual = recorded_time(|| session(call))?;
        report.add(call.compare_result(actual));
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
        let result = recorded_time(|| {
            configmigrate::migrate_file_data(config.classes(), &data, support::VERSION, &[])
        });
        report.add(call.compare_outcome(result.map(|v| Golden::Str(dumps(&v))).map_err(Exc)));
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

#[test]
fn config_readiness() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("config/readiness/config_readiness")?.calls {
        let config = eos_coremodel::pyjson::loads(call.arg("config")?.as_str()?).expect("JSON");
        let Golden::List(location) = call.arg("default_location")? else {
            panic!("a location");
        };
        let location: Vec<_> = location.iter().map(decode).collect();
        let addon = matches!(call.arg("addon")?, Golden::Bool(true));
        let actual = eos_config::readiness::config_readiness(
            &config,
            Some((&location[0], &location[1])),
            addon,
        );
        report.add(call.compare_result(encode(&actual)));
    }
    report.finish();
    Ok(())
}
