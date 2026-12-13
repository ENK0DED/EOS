//! Replays the golden cases of `parity/targets/timewindowmodel.py`: the classes of
//! `akkudoktoreos.config.configabc` declared by this crate, validated, constructed,
//! assigned, copied and dumped as pydantic does.

#[path = "../../eos-pydantic-time/tests/common/mod.rs"]
mod common;

/// `describe` of `parity/targets/pydanticmodels.py`; its `super::encode` is the `encode`
/// of this file, which writes dates and durations in the form of
/// `parity/pydantictimecodec.py`.
#[path = "../../eos-pydantic/tests/common/describe.rs"]
mod describe;

use common::{Registry, context, decode, encode, error_outcome};
use eos_coremodel::error::{PyError, class_name};
use eos_coremodel::pydantic::DumpArgs;
use eos_parity::{Array, Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{Dict, Int, PyErrorValue, Value, try_py_eq};
use eos_pydantic_time::objects::{
    as_datetime, as_duration, from_date, from_datetime, from_duration,
};
use eos_time::context::with_context;
use eos_time::datetime::DateTime;
use eos_time::duration::{Duration, IntervalEnd};
use eos_timewindow::configabc::Cycle;
use eos_timewindow_model::configabc::{
    self, DayNames, GridArgs, Models, SequenceFields, WindowFields,
};
use num_bigint::BigInt;

// ---------------------------------------------------------------- helpers

fn raised(error: &PyErrorValue) -> PyError {
    PyError::new(class_name(&error.class), error.message.clone())
}

fn serialization_raised(error: &SerializationError) -> PyError {
    PyError::new(error.class, error.message.clone())
}

/// `{"ok": value}` or `{"raised": [class, message]}` (`attempt` of the target).
fn attempt(result: Result<Golden, PyError>) -> Golden {
    match result {
        Ok(value) => Golden::map([("ok", value)]),
        Err(error) => Golden::map([(
            "raised",
            Golden::List(vec![
                Golden::Str(error.class.to_owned()),
                Golden::Str(error.message),
            ]),
        )]),
    }
}

/// `outcome(instance)` of the target.
fn outcome(instance: &Value) -> Golden {
    let Value::Model(model) = instance else {
        return Golden::Str(format!("not a model: {}", instance.repr()));
    };
    let options = DumpOptions::default();
    Golden::map([
        (
            "repr",
            attempt(
                model::try_model_repr(model)
                    .map(Golden::Str)
                    .map_err(|e| raised(&e)),
            ),
        ),
        (
            "fields_set",
            Golden::List(
                model
                    .fields_set_sorted()
                    .into_iter()
                    .map(Golden::Str)
                    .collect(),
            ),
        ),
        ("value", encode(instance)),
        (
            "dump",
            attempt(
                serialize::model_dump(instance, &options)
                    .map(|v| encode(&v))
                    .map_err(|e| serialization_raised(&e)),
            ),
        ),
        (
            "dump_json_mode",
            attempt(
                serialize::model_dump_json_mode(instance, &options)
                    .map(|v| encode(&v))
                    .map_err(|e| serialization_raised(&e)),
            ),
        ),
        (
            "dump_json",
            attempt(
                serialize::model_dump_json(instance, &options, None)
                    .map(Golden::Str)
                    .map_err(|e| serialization_raised(&e)),
            ),
        ),
        (
            "eos_dump_json",
            attempt(
                eos_coremodel::pydantic::model_dump_json(instance, &DumpArgs::default(), None)
                    .map(Golden::Str),
            ),
        ),
    ])
}

/// The classes of a call: those of the C locale, or of the weekday names `day_names`.
fn models_of(call: &Call) -> Result<Models, Error> {
    match call.args().get("day_names") {
        None | Some(Golden::Null) => Ok(configabc::models().clone()),
        Some(names) => {
            let names = names
                .as_list()?
                .iter()
                .map(|n| n.as_str().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()?;
            let names: DayNames = names
                .try_into()
                .map_err(|_| Error::Value("day_names: not seven names".into()))?;
            Ok(Models::new(names))
        }
    }
}

fn registry(models: &Models) -> Registry {
    let mut registry = Registry::default();
    registry.add(&models.all());
    registry
}

fn decoded(golden: &Golden, registry: &Registry) -> Value {
    decode(golden, registry).unwrap_or_else(|e| panic!("no Rust form: {}", e.0))
}

fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

/// `{"ok": outcome}` or `{"error": ...}` of a validation; another exception is raised.
fn validation_outcome(result: Result<Value, ModelError>) -> Result<Golden, PyError> {
    match result {
        Ok(instance) => Ok(Golden::map([("ok", outcome(&instance))])),
        Err(ModelError::Validation(error)) => error_outcome(&error)
            .map(|e| Golden::map([("error", e)]))
            .map_err(|e| serialization_raised(&e)),
        Err(ModelError::Raised(error)) => Err(raised(&error)),
    }
}

/// `error_outcome` of a `ValidationError`, `None` without one.
fn optional_error(result: Result<(), ModelError>) -> Result<Golden, PyError> {
    match result {
        Ok(()) => Ok(Golden::Null),
        Err(ModelError::Validation(error)) => {
            error_outcome(&error).map_err(|e| serialization_raised(&e))
        }
        Err(ModelError::Raised(error)) => Err(raised(&error)),
    }
}

/// A recorded call the replay does not compare: its case, label and why.
struct Skip {
    case: &'static str,
    label: &'static str,
    reason: &'static str,
}

/// Every call the replays skip. A replay fails if it does not skip one of them.
const SKIPS: &[Skip] = &[Skip {
    case: "timewindow_model/time_window/validate_day_of_week_with_locale",
    label: "true",
    // WAITING (eos-pydantic): pydantic-core dumps a bool in a union of int and str as an
    // int in mode json (`1`); eos-pydantic writes `true`. Only `model_construct` and
    // `model_copy(update=...)` put a bool there.
    reason: "eos-pydantic dumps a bool in Union[int, str] as true in mode json",
}];

fn replay(
    name: &str,
    mut each: impl FnMut(&Call) -> Result<Result<(), eos_parity::Mismatch>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    let mut skipped = Vec::new();
    for call in &Case::load(name)?.calls {
        if let Some(skip) = SKIPS
            .iter()
            .find(|skip| skip.case == name && skip.label == call.label)
        {
            call.skip(skip.reason);
            skipped.push(skip.label);
            continue;
        }
        report.add(each(call)?);
    }
    report.finish();
    let expected: Vec<&str> = SKIPS
        .iter()
        .filter(|skip| skip.case == name)
        .map(|skip| skip.label)
        .collect();
    assert_eq!(skipped, expected, "{name}: the skipped calls");
    Ok(())
}

// ---------------------------------------------------------------- cases

#[test]
fn describe() -> Result<(), Error> {
    let models = configabc::models();
    let registry = registry(models);
    replay("timewindow_model/describe", |call| {
        let class = registry.model(str_arg(call, "model")?);
        Ok(call.compare_result(describe::description(class)))
    })
}

#[test]
fn validate() -> Result<(), Error> {
    replay("timewindow_model/time_window/validate", |call| {
        let models = models_of(call)?;
        let registry = registry(&models);
        let class = registry.model(str_arg(call, "model")?);
        let data = call.arg("data")?;
        let kind = str_arg(call, "kind")?;
        let outcome = with_context(context(call)?, || {
            let result = match kind {
                "python" | "init" => model::model_validate(class, &decoded(data, &registry), None),
                "strict" => model::model_validate(class, &decoded(data, &registry), Some(true)),
                "json" => model::model_validate_json(class, data.as_str()?, None),
                "json_strict" => model::model_validate_json(class, data.as_str()?, Some(true)),
                other => return Err(Error::Value(format!("unknown kind {other}"))),
            };
            Ok(validation_outcome(result))
        })?;
        Ok(call.compare_outcome(outcome))
    })
}

#[test]
fn construct() -> Result<(), Error> {
    let registry = registry(configabc::models());
    replay("timewindow_model/time_window/construct", |call| {
        let class = registry.model(str_arg(call, "model")?);
        let data = decoded(call.arg("data")?, &registry);
        let outcome = with_context(context(call)?, || {
            let Value::Dict(dict) = &data else {
                return Golden::Str("no dict".into());
            };
            let values = dict
                .iter()
                .map(|(k, v)| (k.str(), v.clone()))
                .collect::<Vec<_>>();
            match model::model_construct(class, values) {
                Ok(instance) => outcome(&instance),
                Err(error) => Golden::Str(error.message),
            }
        });
        Ok(call.compare_result(outcome))
    })
}

#[test]
fn validate_day_of_week_with_locale() -> Result<(), Error> {
    replay(
        "timewindow_model/time_window/validate_day_of_week_with_locale",
        |call| {
            let models = models_of(call)?;
            let registry = registry(&models);
            let class = registry.model(str_arg(call, "model")?);
            let data = decoded(call.arg("data")?, &registry);
            let fields_set = match call.args().get("fields_set") {
                None | Some(Golden::Null) => None,
                Some(names) => Some(
                    names
                        .as_list()?
                        .iter()
                        .map(|n| n.as_str().map(str::to_owned))
                        .collect::<Result<Vec<_>, _>>()?,
                ),
            };
            let outcome = with_context(context(call)?, || -> Result<Golden, PyError> {
                let Value::Dict(dict) = &data else {
                    return Ok(Golden::Str("no dict".into()));
                };
                let values = dict.iter().map(|(k, v)| (k.str(), v.clone())).collect();
                let mut instance = model::model_construct(class, values).map_err(|e| raised(&e))?;
                // `model_construct(_fields_set, ...)`.
                if let (Some(names), Value::Model(model)) = (&fields_set, &mut instance) {
                    model.fields_set.clone_from(names);
                }
                match configabc::validate_day_of_week_with_locale(
                    &mut instance,
                    &models.day_name_refs(),
                ) {
                    Ok(()) => Ok(Golden::map([
                        ("same", Golden::Bool(true)),
                        ("instance", outcome(&instance)),
                    ])),
                    Err(ModelError::Raised(error)) => Err(raised(&error)),
                    Err(ModelError::Validation(error)) => {
                        Err(PyError::new("ValidationError", error.to_string()))
                    }
                }
            });
            Ok(call.compare_outcome(outcome))
        },
    )
}

#[test]
fn assign() -> Result<(), Error> {
    replay("timewindow_model/time_window/assign", |call| {
        let models = models_of(call)?;
        let registry = registry(&models);
        let class = registry.model(str_arg(call, "model")?);
        let data = decoded(call.arg("data")?, &registry);
        let value = decoded(call.arg("value")?, &registry);
        let name = str_arg(call, "name")?;
        let outcome = with_context(context(call)?, || -> Result<Golden, PyError> {
            let mut instance = match model::model_validate(class, &data, None) {
                Ok(instance) => instance,
                Err(ModelError::Raised(error)) => return Err(raised(&error)),
                Err(ModelError::Validation(error)) => {
                    return Err(PyError::new("ValidationError", error.to_string()));
                }
            };
            let error = optional_error(model::setattr(&mut instance, name, value.clone()))?;
            Ok(Golden::map([
                ("error", error),
                ("instance", outcome(&instance)),
            ]))
        });
        Ok(call.compare_outcome(outcome))
    })
}

#[test]
fn equal() -> Result<(), Error> {
    let registry = registry(configabc::models());
    replay("timewindow_model/time_window/equal", |call| {
        let class = registry.model(str_arg(call, "model")?);
        let data = decoded(call.arg("data")?, &registry);
        let update = decoded(call.arg("update")?, &registry);
        let outcome = with_context(context(call)?, || -> Result<Golden, PyError> {
            let validated = || {
                model::model_validate(class, &data, None).map_err(|e| match e {
                    ModelError::Raised(error) => raised(&error),
                    ModelError::Validation(error) => {
                        PyError::new("ValidationError", error.to_string())
                    }
                })
            };
            let first = validated()?;
            let Value::Dict(update) = &update else {
                return Ok(Golden::Str("no dict".into()));
            };
            let update = update.iter().map(|(k, v)| (k.str(), v.clone())).collect();
            let updated = model::model_copy(&first, Some(update), false);
            let eq = |a: &Value, b: &Value| try_py_eq(a, b).map_err(|e| raised(&e));
            Ok(Golden::map([
                (
                    "copy",
                    Golden::Bool(eq(&model::model_copy(&first, None, false), &first)?),
                ),
                (
                    "deep",
                    Golden::Bool(eq(&model::model_copy(&first, None, true), &first)?),
                ),
                ("other", Golden::Bool(eq(&validated()?, &first)?)),
                ("updated", outcome(&updated)),
                ("updated_equal", Golden::Bool(eq(&updated, &first)?)),
            ]))
        });
        Ok(call.compare_outcome(outcome))
    })
}

/// `_result` of the target: an `Interval` with its ends and the fields of its `timedelta`.
fn method_result(duration: &Duration) -> Golden {
    let Some(interval) = &duration.interval else {
        return encode(&from_duration(duration.clone()));
    };
    let end = |end: &IntervalEnd| match end {
        IntervalEnd::DateTime(dt) => encode(&from_datetime(dt.clone())),
        IntervalEnd::Date(date) => encode(&from_date(*date)),
    };
    Golden::List(vec![
        Golden::Str("interval".into()),
        end(&interval.start),
        end(&interval.end),
        Golden::Int(duration.td.days()),
        Golden::Int(duration.td.seconds()),
        Golden::Int(duration.td.microseconds()),
    ])
}

fn optional_datetime(value: Option<DateTime>) -> Golden {
    value.map_or(Golden::Null, |dt| encode(&from_datetime(dt)))
}

/// `getattr(window, name)(*args)` of a validated or constructed window.
fn call_method(fields: &WindowFields, name: &str, args: &[Value]) -> Result<Golden, PyErrorValue> {
    let datetime = |i: usize| args.get(i).and_then(as_datetime);
    let duration = |i: usize| args.get(i).and_then(as_duration);
    let unknown = || PyErrorValue {
        class: "TypeError".into(),
        message: format!("no Rust form of the arguments of {name}"),
    };
    Ok(match name {
        "contains" => Golden::Bool(fields.contains(datetime(0).ok_or_else(unknown)?, duration(1))?),
        "earliest_start_time" => optional_datetime(
            fields.earliest_start_time(duration(0).ok_or_else(unknown)?, datetime(1))?,
        ),
        "latest_start_time" => optional_datetime(
            fields.latest_start_time(duration(0).ok_or_else(unknown)?, datetime(1))?,
        ),
        "can_fit_duration" => {
            Golden::Bool(fields.can_fit_duration(duration(0).ok_or_else(unknown)?, datetime(1))?)
        }
        "available_duration" => fields
            .available_duration(datetime(0))?
            .map_or(Golden::Null, |d| method_result(&d)),
        "_window_start_end" => {
            let (start, end) = fields.window_start_end(datetime(0).ok_or_else(unknown)?)?;
            Golden::List(vec![
                encode(&from_datetime(start)),
                encode(&from_datetime(end)),
            ])
        }
        "_matches_start_date" => {
            Golden::Bool(fields.matches_start_date(datetime(0).ok_or_else(unknown)?)?)
        }
        _ => return Err(unknown()),
    })
}

#[test]
fn method() -> Result<(), Error> {
    let registry = registry(configabc::models());
    replay("timewindow_model/time_window/method", |call| {
        let class = registry.model(str_arg(call, "model")?);
        let data = decoded(call.arg("data")?, &registry);
        let construct = call.arg("construct")?.as_bool()?;
        let name = str_arg(call, "name")?;
        let args = call
            .arg("args")?
            .as_list()?
            .iter()
            .map(|arg| decoded(arg, &registry))
            .collect::<Vec<_>>();
        let outcome = with_context(context(call)?, || -> Result<Golden, PyError> {
            let instance = if construct {
                let Value::Dict(dict) = &data else {
                    return Ok(Golden::Str("no dict".into()));
                };
                let values = dict.iter().map(|(k, v)| (k.str(), v.clone())).collect();
                model::model_construct(class, values).map_err(|e| raised(&e))?
            } else {
                model::model_validate(class, &data, None).map_err(|e| match e {
                    ModelError::Raised(error) => raised(&error),
                    ModelError::Validation(error) => {
                        PyError::new("ValidationError", error.to_string())
                    }
                })?
            };
            let Value::Model(model) = &instance else {
                return Ok(Golden::Str("not a model".into()));
            };
            call_method(&WindowFields::of(model), name, &args).map_err(|e| raised(&e))
        });
        Ok(call.compare_outcome(outcome))
    })
}

fn window_ref(place: usize) -> Golden {
    Golden::map([(
        "window",
        Golden::Int(i64::try_from(place).unwrap_or(i64::MAX)),
    )])
}

fn tagged(tag: &str, items: Vec<Golden>) -> Golden {
    Golden::map([(tag, Golden::List(items))])
}

/// The items of `windows` of a sequence instance.
fn windows_of(instance: &Value) -> Vec<Value> {
    match instance {
        Value::Model(model) => match model.get("windows") {
            Some(Value::List(items)) => items.clone(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The grid arguments `start_datetime, end_datetime, interval, dropna, boundary,
/// align_to_interval`.
fn grid_of(args: &[Value]) -> Option<GridArgs<'_>> {
    let flag = |i: usize| match args.get(i) {
        Some(Value::Bool(b)) => Some(*b),
        _ => None,
    };
    let Some(Value::Str(boundary)) = args.get(4) else {
        return None;
    };
    Some(GridArgs {
        start_datetime: args.first().and_then(as_datetime)?,
        end_datetime: args.get(1).and_then(as_datetime)?,
        interval: args.get(2).and_then(as_duration)?,
        dropna: flag(3)?,
        boundary,
        align_to_interval: flag(5)?,
    })
}

/// A cycle as Python's `int`.
fn cycle_golden(cycle: Cycle) -> Golden {
    let int = match cycle {
        Cycle::Int(i) => Int::Small(i),
        Cycle::Big(f) => match format!("{f:.0}").parse::<BigInt>() {
            Ok(big) => Int::Big(big),
            Err(_) => return Golden::Null,
        },
    };
    encode(&Value::Int(int))
}

/// What a sequence method gives the target: its result, or the parts of `to_series`.
enum SequenceResult {
    Value(Golden),
    Series(Vec<DateTime>, Vec<f64>),
}

/// `getattr(sequence, name)(*args)` on the instance; `places` are the places in the
/// original `windows` of the items, kept up to date by the mutating methods.
fn call_sequence_method(
    instance: &mut Value,
    places: &mut Vec<usize>,
    name: &str,
    args: &[Value],
) -> Result<SequenceResult, PyErrorValue> {
    let datetime = |i: usize| args.get(i).and_then(as_datetime);
    let duration = |i: usize| args.get(i).and_then(as_duration);
    let unknown = || PyErrorValue {
        class: "TypeError".into(),
        message: format!("no Rust form of the arguments of {name}"),
    };
    let int = |i: usize| match args.get(i) {
        Some(Value::Int(eos_pydantic::value::Int::Small(n))) => Ok(*n),
        _ => Err(unknown()),
    };
    let fields = {
        let Value::Model(model) = &*instance else {
            return Err(unknown());
        };
        SequenceFields::of(model)?
    };
    let place = |i: usize| window_ref(places[i]);
    let list = |found: Vec<usize>| tagged("list", found.into_iter().map(place).collect());
    let grid = || grid_of(args).ok_or_else(unknown);
    let value = match name {
        "contains" => Golden::Bool(fields.contains(datetime(0).ok_or_else(unknown)?, duration(1))?),
        "earliest_start_time" => optional_datetime(
            fields.earliest_start_time(duration(0).ok_or_else(unknown)?, datetime(1))?,
        ),
        "latest_start_time" => optional_datetime(
            fields.latest_start_time(duration(0).ok_or_else(unknown)?, datetime(1))?,
        ),
        "can_fit_duration" => {
            Golden::Bool(fields.can_fit_duration(duration(0).ok_or_else(unknown)?, datetime(1))?)
        }
        "available_duration" => fields
            .available_duration(datetime(0))?
            .map_or(Golden::Null, |d| method_result(&d)),
        "get_applicable_windows" => list(fields.get_applicable_windows(datetime(0))?),
        "find_windows_for_duration" => {
            list(fields.find_windows_for_duration(duration(0).ok_or_else(unknown)?, datetime(1))?)
        }
        "get_all_possible_start_times" => tagged(
            "list",
            fields
                .get_all_possible_start_times(duration(0).ok_or_else(unknown)?, datetime(1))?
                .into_iter()
                .map(|(earliest, latest, i)| {
                    tagged(
                        "tuple",
                        vec![
                            encode(&from_datetime(earliest)),
                            encode(&from_datetime(latest)),
                            place(i),
                        ],
                    )
                })
                .collect(),
        ),
        "to_array" => Golden::from(fields.to_array(&grid()?)?),
        "get_value_for_datetime" => {
            encode(&fields.get_value_for_datetime(datetime(0).ok_or_else(unknown)?)?)
        }
        "num_cycles" => Golden::Int(i64::try_from(fields.num_cycles()?).unwrap_or(i64::MAX)),
        "cycle_to_array" => {
            let cycle = Cycle::Int(int(0)?);
            let rest = &args[1..];
            Golden::from(fields.cycle_to_array(cycle, &grid_of(rest).ok_or_else(unknown)?)?)
        }
        "cycles_to_matrix" => {
            let (cycles, matrix) = fields.cycles_to_matrix(
                datetime(0).ok_or_else(unknown)?,
                datetime(1).ok_or_else(unknown)?,
                duration(2).ok_or_else(unknown)?,
            )?;
            tagged(
                "tuple",
                vec![
                    tagged("list", cycles.into_iter().map(cycle_golden).collect()),
                    Golden::Array(Array::from(&matrix)),
                ],
            )
        }
        "to_series" => {
            let (timestamps, values) = fields.to_series(&grid()?)?;
            return Ok(SequenceResult::Series(timestamps, values));
        }
        "__len__" => Golden::Int(i64::try_from(fields.len()).unwrap_or(i64::MAX)),
        "__iter__" => list((0..fields.len()).collect()),
        "__getitem__" => place(fields.get(int(0)?)?),
        "remove_window" => {
            configabc::remove_window(instance, int(0)?)?;
            let removed = fields.remove_place(int(0)?)?;
            let golden = window_ref(places.remove(removed));
            return Ok(SequenceResult::Value(golden));
        }
        "clear_windows" => {
            configabc::clear_windows(instance)?;
            places.clear();
            Golden::Null
        }
        "add_window" => {
            configabc::add_window(instance, args.first().cloned().ok_or_else(unknown)?)?;
            places.push(places.len());
            Golden::Null
        }
        "sort_windows_by_start_time" => {
            let order = fields.sort_order(datetime(0))?;
            configabc::sort_windows_by_start_time(instance, datetime(0))?;
            *places = order.into_iter().map(|i| places[i]).collect();
            Golden::Null
        }
        _ => return Err(unknown()),
    };
    Ok(SequenceResult::Value(value))
}

#[test]
fn sequence_method() -> Result<(), Error> {
    replay_sequence_method("timewindow_model/sequence/sequence_method")
}

#[test]
fn value_sequence_method() -> Result<(), Error> {
    replay_sequence_method("timewindow_model/value_sequence/sequence_method")
}

fn replay_sequence_method(case: &str) -> Result<(), Error> {
    let registry = registry(configabc::models());
    replay(case, |call| {
        let class = registry.model(str_arg(call, "model")?);
        let data = decoded(call.arg("data")?, &registry);
        let construct = call.arg("construct")?.as_bool()?;
        let name = str_arg(call, "name")?;
        let args = call
            .arg("args")?
            .as_list()?
            .iter()
            .map(|arg| decoded(arg, &registry))
            .collect::<Vec<_>>();
        let outcome = with_context(context(call)?, || -> Result<_, PyError> {
            let mut instance = if construct {
                let Value::Dict(dict) = &data else {
                    return Err(PyError::new("TypeError", "no dict"));
                };
                let values = dict.iter().map(|(k, v)| (k.str(), v.clone())).collect();
                model::model_construct(class, values).map_err(|e| raised(&e))?
            } else {
                model::model_validate(class, &data, None).map_err(|e| match e {
                    ModelError::Raised(error) => raised(&error),
                    ModelError::Validation(error) => {
                        PyError::new("ValidationError", error.to_string())
                    }
                })?
            };
            let mut objects = windows_of(&instance);
            let mut places: Vec<usize> = (0..objects.len()).collect();
            if name == "add_window" {
                objects.extend(args.first().cloned());
            }
            let result = call_sequence_method(&mut instance, &mut places, name, &args)
                .map_err(|e| raised(&e))?;
            // The windows after the call, read from the instance: the place of each among
            // the objects before it (each instance has its own `_uuid`). A window with a NaN
            // value equals no window, itself included: its debug form finds it.
            let mut used = vec![false; objects.len()];
            let mut after = Vec::new();
            for item in windows_of(&instance) {
                let same = |i: usize| {
                    try_py_eq(&objects[i], &item).unwrap_or(false)
                        || format!("{:?}", objects[i]) == format!("{item:?}")
                };
                let found = (0..objects.len())
                    .find(|&i| !used[i] && same(i))
                    .ok_or_else(|| PyError::new("LookupError", "a window of no place"))?;
                used[found] = true;
                after.push(window_ref(found));
            }
            Ok((result, Golden::List(after)))
        });
        Ok(match outcome {
            Ok((SequenceResult::Value(result), windows)) => {
                call.compare_result(Golden::map([("result", result), ("windows", windows)]))
            }
            Ok((SequenceResult::Series(timestamps, values), windows)) => {
                let stamps = timestamps
                    .into_iter()
                    .map(|t| encode(&from_datetime(t)))
                    .collect();
                // WAITING (eos-pandas-time): the Series pandas builds from them.
                call.skip_result_entry("series", "pd.Series has no Rust port yet");
                let windows = call.compare_result_entry("windows", windows);
                call.compare_result_entry(
                    "result",
                    Golden::map([
                        ("timestamps", Golden::List(stamps)),
                        ("values", Golden::from(values)),
                    ]),
                )
                .and(windows)
            }
            Err(error) => call.compare_raised(&error),
        })
    })
}

/// A validated instance gives the plain sequences of `eos-timewindow` that `eos-objective`
/// and `eos-appliance` take, with the windows and values it holds; an instance of
/// `model_construct` with an item that is no window gives none.
#[test]
fn plain_sequences() -> Result<(), PyError> {
    let models = configabc::models();
    let dict = |entries: Vec<(&str, Value)>| {
        let mut dict = Dict::new();
        for (key, value) in entries {
            dict.insert(Value::Str(key.into()), value);
        }
        Value::Dict(dict)
    };
    let window = |start: &str, value: f64| {
        dict(vec![
            ("start_time", Value::Str(start.into())),
            ("duration", Value::Str("1 hour".into())),
            ("value", Value::Float(value)),
        ])
    };
    let data = dict(vec![(
        "windows",
        Value::List(vec![window("08:00", 1.0), window("10:00", 2.5)]),
    )]);
    let validated = model::model_validate(&models.cycle_time_window_sequence, &data, None)
        .map_err(|_| PyError::new("ValidationError", "the cycle sequence"))?;
    let Value::Model(instance) = &validated else {
        return Err(PyError::new("TypeError", "not a model"));
    };
    let fields = SequenceFields::of(instance).map_err(|e| raised(&e))?;
    let cycles = fields
        .to_plain_cycles()
        .ok_or_else(|| PyError::new("TypeError", "no plain cycles"))?;
    let values: Vec<Option<f64>> = cycles.windows.iter().map(|w| w.value).collect();
    assert_eq!(values, [Some(1.0), Some(2.5)]);
    let plain = fields
        .to_plain()
        .ok_or_else(|| PyError::new("TypeError", "no plain sequence"))?;
    let hours: Vec<u32> = plain.windows.iter().map(|w| w.start_time.hour).collect();
    assert_eq!(hours, [8, 10]);
    assert!(fields.to_plain_values().is_some());

    let constructed = model::model_construct(
        &models.cycle_time_window_sequence,
        vec![("windows".into(), Value::List(vec![Value::Str("x".into())]))],
    )
    .map_err(|e| raised(&e))?;
    let Value::Model(instance) = &constructed else {
        return Err(PyError::new("TypeError", "not a model"));
    };
    let fields = SequenceFields::of(instance).map_err(|e| raised(&e))?;
    assert!(fields.to_plain().is_none() && fields.to_plain_cycles().is_none());
    Ok(())
}

/// `None` inside `depth` lists of one item, as `_nested` of the target builds it.
fn nested(depth: i64) -> Value {
    let mut value = Value::None;
    for _ in 0..depth {
        value = Value::List(vec![value]);
    }
    value
}

/// `TimeWindow.transform_to_duration` called directly, on a thread with the 2 MiB stack of
/// a spawned Rust thread: a value nested 1,000 lists deep is not walked.
#[test]
fn transform_to_duration() -> Result<(), Error> {
    let run = || {
        let registry = registry(configabc::models());
        replay(
            "timewindow_model/time_window/transform_to_duration",
            |call| {
                let mut value = decoded(call.arg("value")?, &registry);
                let depth = call.arg("depth")?.as_i64()?;
                if depth > 0 {
                    let deep = nested(depth);
                    match (call.arg("place")?, &mut value) {
                        (Golden::Null, _) => value = deep,
                        (place, Value::List(items)) => {
                            let place = place.as_usize()?;
                            if let Some(item) = items.get_mut(place) {
                                *item = deep;
                            }
                        }
                        _ => {}
                    }
                }
                let outcome = with_context(context(call)?, || {
                    configabc::transform_to_duration(&value)
                        .map(|d| encode(&from_duration(d)))
                        .map_err(|e| raised(&configabc::exception(&e)))
                });
                Ok(call.compare_outcome(outcome))
            },
        )
    };
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(run)
        .map_err(|e| Error::Value(e.to_string()))?
        .join()
        .map_err(|_| Error::Value("the replay thread panicked".into()))?
}
