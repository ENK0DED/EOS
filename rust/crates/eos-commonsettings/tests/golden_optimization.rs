//! Replays the golden cases of `optimization/optimization.py`
//! (`parity/targets/commonsettings.py`).

mod common;

use common::{Raised, decode, encode, error_outcome, in_context, str_arg};
use eos_commonsettings::optimization;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::value::Value;

#[test]
fn optimization_validate() -> Result<(), Error> {
    // WAITING (eos-coremodel): `pyjson::loads` refuses a lone surrogate escape
    // (`LoneSurrogate`) and stops at 500 nested containers (`RecursionError`) where
    // Python's `json` reads both; the former penalties are decoded before the penalties
    // given now take precedence.
    common::skip_case(
        "commonsettings/optimization/validate_json_limits",
        "the JSON reader of eos-coremodel has other limits",
    )?;
    common::replay_validate("commonsettings/optimization/validate")
}

#[test]
fn optimization_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/optimization/assign")
}

/// Replays the calls of a wrapper of `_observed_call`: the result encoded (`ok`), the
/// `ValidationError` (`error`) or another exception (`raised`), with the observations.
fn replay_observed(
    name: &str,
    f: impl Fn(&Call) -> Result<Value, ModelError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let (result, observed) = in_context(call, || f(call));
        let outcome = match result {
            Ok(value) => ("ok", encode(&value)),
            Err(ModelError::Validation(error)) => ("error", error_outcome(&error)),
            Err(ModelError::Raised(error)) => (
                "raised",
                Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
            ),
        };
        let mut pairs = vec![outcome];
        observed.add_to(&mut pairs);
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::map(pairs))));
    }
    report.finish();
    Ok(())
}

#[test]
fn normalize_optimization_settings() -> Result<(), Error> {
    replay_observed(
        "commonsettings/optimization/normalize_optimization_settings_observed",
        |call| {
            let migration = matches!(call.arg("migration"), Ok(Golden::Bool(true)));
            optimization::normalize_optimization_settings(
                &decode(call.arg("value").expect("value")),
                migration,
            )
        },
    )
}

#[test]
fn client_optimization_settings() -> Result<(), Error> {
    replay_observed(
        "commonsettings/optimization/client_optimization_settings_observed",
        |call| {
            optimization::client_optimization_settings(&decode(call.arg("value").expect("value")))
        },
    )
}

#[test]
fn former_planning_values() -> Result<(), Error> {
    replay_observed(
        "commonsettings/optimization/former_planning_values_observed",
        |call| {
            optimization::former_planning_values(
                str_arg(call, "section").expect("section"),
                &decode(call.arg("former").expect("former")),
            )
            .map(Value::Dict)
        },
    )
}

#[test]
fn ignore_former_search_setting() -> Result<(), Error> {
    replay_observed(
        "commonsettings/optimization/ignore_former_search_setting_observed",
        |call| {
            optimization::ignore_former_search_setting(
                str_arg(call, "path").expect("path"),
                &decode(call.arg("value").expect("value")),
            )
            .map(|()| Value::None)
        },
    )
}

#[test]
fn planning_setting_path() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/optimization/planning_setting_path")?.calls {
        let path = str_arg(call, "path")?;
        report.add(call.compare_outcome(Ok::<_, Raised>(Golden::Str(
            optimization::planning_setting_path(path),
        ))));
    }
    report.finish();
    Ok(())
}

#[test]
fn optimization_constants() -> Result<(), Error> {
    let strs = |items: Vec<&str>| {
        Golden::List(
            items
                .into_iter()
                .map(|item| Golden::Str(item.to_owned()))
                .collect(),
        )
    };
    let mut report = Report::new();
    for call in &Case::load("commonsettings/optimization/optimization_constants")?.calls {
        report.add(
            call.compare_outcome(Ok::<_, Raised>(Golden::map([
                (
                    "FORMER_PLANNING_FIELDS",
                    strs(optimization::FORMER_PLANNING_FIELDS.to_vec()),
                ),
                (
                    "GENETIC0_MEASUREMENT_MAX_AGE_SECONDS",
                    Golden::from(optimization::GENETIC0_MEASUREMENT_MAX_AGE_SECONDS),
                ),
                (
                    "FORMER_SEARCH_SETTINGS",
                    strs(
                        optimization::former_search_settings()
                            .into_iter()
                            .map(|(path, _)| path)
                            .collect(),
                    ),
                ),
            ]))),
        );
    }
    report.finish();
    Ok(())
}
