//! Replays the golden cases of `SettingsBaseModel`, `EnergyManagementCommonSettings`,
//! `LoggingCommonSettings`, `UtilsCommonSettings` and `SearchCommonSettings`
//! (`parity/targets/commonsettings.py`).

mod common;

use common::{Raised, registry, str_arg};
use eos_commonsettings::{configabc, emsettings, logsettings};
use eos_parity::{Case, Error, Report, Value as Golden};

#[test]
fn settings_base_validate() -> Result<(), Error> {
    // WAITING (eos-pydantic): a model class has no ClassVar metadata, so an assignment of
    // `config` on an instance is the validation error `no_such_attribute` where Python
    // raises `AttributeError: 'config' is a ClassVar of ...`.
    common::skip_case(
        "commonsettings/configabc/assign_classvar",
        "eos-pydantic declares no class variables",
    )?;
    common::replay_validate("commonsettings/settingsbase/validate")
}

#[test]
fn settings_base_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/settingsbase/assign")
}

#[test]
fn utils_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/utils/assign")
}

#[test]
fn utils_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/utils/validate")
}

#[test]
fn ems_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/ems/validate")
}

#[test]
fn ems_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/ems/assign")
}

#[test]
fn logging_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/logging/validate")
}

#[test]
fn logging_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/logging/assign")
}

#[test]
fn search_validate() -> Result<(), Error> {
    common::replay_validate("commonsettings/search/validate")
}

#[test]
fn search_assign() -> Result<(), Error> {
    common::replay_assign("commonsettings/search/assign")
}

#[test]
fn dumps() -> Result<(), Error> {
    common::replay_dump("commonsettings/dump")
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    common::replay_describe("commonsettings/describe")
}

/// Calls of a function of the environment: `is_home_assistant_addon_env(env)` and its
/// siblings.
fn replay_env<T: Into<Golden>>(name: &str, f: impl Fn() -> Result<T, Raised>) -> Result<(), Error> {
    // The classes are built before the first environment of a call is installed.
    common::registry();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let mut context = vec![("env", call.arg("env")?.clone())];
        if let Some(docker) = call.args().get("docker") {
            context.push(("docker", docker.clone()));
        }
        let (runtime, _) = common::runtime_of(Some(&Golden::map(context)));
        let outcome = eos_commonsettings::runtime::scoped(runtime, &f);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_home_assistant_addon() -> Result<(), Error> {
    replay_env(
        "commonsettings/configabc/is_home_assistant_addon_env",
        || Ok(configabc::is_home_assistant_addon()),
    )
}

#[test]
fn runtime_environment() -> Result<(), Error> {
    replay_env("commonsettings/configabc/runtime_environment_env", || {
        configabc::runtime_environment(configabc::REFERENCE_PYTHON_VERSION)
            .map_err(|error| Raised::from(&error))
    })
}

#[test]
fn ems_default_mode() -> Result<(), Error> {
    replay_env("commonsettings/ems/ems_default_mode_env", || {
        Ok(common::encode(&emsettings::ems_default_mode()))
    })
}

#[test]
fn logging_levels() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/logging/logging_levels")?.calls {
        report.add(
            call.compare_result(Golden::List(
                logsettings::LOGGING_LEVELS
                    .iter()
                    .map(|level| Golden::Str((*level).to_owned()))
                    .collect(),
            )),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn validate_level_called_directly() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/logging/validate_level_observed")?.calls {
        let value = common::decode(call.arg("value")?);
        let outcome = match logsettings::validate_level(&value) {
            Ok(level) => ("ok", common::encode(&level)),
            Err(error) => (
                "raised",
                common::raised_entry(&common::fn_error_raised(error)),
            ),
        };
        report.add(call.compare_result(Golden::map([outcome])));
    }
    report.finish();
    Ok(())
}

#[test]
fn enum_members() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("commonsettings/enum_members")?.calls {
        let class = &registry().enums[str_arg(call, "name")?];
        report.add(
            call.compare_result(Golden::List(
                class
                    .members
                    .iter()
                    .map(|(name, value)| {
                        Golden::List(vec![Golden::Str(name.clone()), common::encode(value)])
                    })
                    .collect(),
            )),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn model_docs() -> Result<(), Error> {
    let names = [
        "SettingsBaseModel",
        "EnergyManagementCommonSettings",
        "LoggingCommonSettings",
        "UtilsCommonSettings",
        "SearchCommonSettings",
        "OptimizationCommonSettings",
        "ServerCommonSettings",
        "EOSdashPlanSettings",
        "EOSdashCommonSettings",
    ];
    let registry = registry();
    let docs = Golden::Map(
        names
            .iter()
            .map(|name| {
                let doc = registry
                    .model(name)
                    .doc
                    .clone()
                    .map_or(Golden::Null, Golden::Str);
                ((*name).to_owned(), doc)
            })
            .collect(),
    );
    let mut report = Report::new();
    for call in &Case::load("commonsettings/model_docs")?.calls {
        report.add(call.compare_outcome(Ok::<_, Raised>(docs.clone())));
    }
    report.finish();
    Ok(())
}
