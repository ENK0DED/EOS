//! Replays the golden case of `CacheCommonSettings` (`parity/targets/corecache.py`,
//! `run_cache_settings`).

use eos_cache::cachesettings::{General, cache_common_settings, path};
use eos_coremodel::pydantic::to_json;
use eos_parity::{Case, Error, Report, Value};
use eos_pydantic::model::{Error as ModelError, model_validate};
use eos_pydantic::value::{Dict, Int, Value as Py};

fn bad(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

fn py(value: &Value) -> Result<Py, Error> {
    Ok(match value {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Int(i) => Py::Int(Int::Small(*i)),
        Value::Float(f) => Py::Float(*f),
        Value::Str(s) => Py::Str(s.clone()),
        other => return Err(bad(format!("cannot convert {other:?}"))),
    })
}

fn raises(class: &str, message: &str) -> Value {
    Value::map([(
        "raises",
        Value::List(vec![Value::from(class), Value::from(message)]),
    )])
}

fn run(data: &Value, addon: bool, folder: Option<&str>) -> Result<Value, Error> {
    let mut dict = Dict::new();
    for (key, value) in data.as_map()?.iter() {
        dict.insert(Py::Str(key.clone()), py(value)?);
    }
    let settings = match model_validate(&cache_common_settings(), &Py::Dict(dict), None) {
        Ok(settings) => settings,
        Err(ModelError::Validation(error)) => {
            return Ok(raises("ValidationError", &error.to_string()));
        }
        Err(ModelError::Raised(error)) => return Ok(raises(&error.class, &error.message)),
    };
    let general = General {
        home_assistant_addon: addon,
        data_folder_path: folder.map(str::to_owned),
    };
    let json = to_json(&settings).map_err(|e| bad(e.message))?;
    let found = path(&settings, &general).map_err(|e| bad(e.message))?;
    Ok(Value::map([
        ("repr", Value::from(settings.repr().as_str())),
        ("json", Value::from(json.as_str())),
        (
            "path",
            found.map_or(Value::Null, |p| {
                Value::List(vec![
                    Value::from("PosixPath"),
                    Value::from(p.str().as_str()),
                ])
            }),
        ),
    ]))
}

#[test]
fn cache_settings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/settings/run_cache_settings")?.calls {
        let folder = match call.arg("data_folder_path")? {
            Value::Null => None,
            other => Some(other.as_str()?),
        };
        let actual = run(
            call.arg("data")?,
            call.arg("home_assistant_addon")?.as_bool()?,
            folder,
        )?;
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
