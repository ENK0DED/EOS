//! The replay of `parity/targets/providersettings.py`: the classes of the crate with a
//! stand-in of the provider ids, and one replay per recorded function.
//!
//! The golden form of values and outcomes is that of `eos-pydantic/tests/common`
//! (`parity/pydanticcodec.py`), which the test files include as `common`.

#![allow(dead_code)] // each test file uses some of them

use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::{self as core, DumpArgs};
use eos_coremodel::pyjson::Indent;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_providersettings::seams::{PredictionProviderIds, ProviderKind};
use eos_providersettings::{Classes, DATE_FIELDS_WAITING};
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::value::{Dict, PyErrorValue, Value};

use crate::common::{self, Registry, attempt, decode, encode, error_outcome, instance_outcome};

/// The ids `prediction_provider_ids` returns in the reference: a stand-in of the seam,
/// checked against the recording by the case `providersettings/provider_ids`.
pub struct RecordedIds;

impl PredictionProviderIds for RecordedIds {
    fn prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String> {
        let ids: &[&str] = match kind {
            ProviderKind::ElecPrice => &[
                "ElecPriceAkkudoktor",
                "ElecPriceEnergyCharts",
                "ElecPriceFixed",
                "ElecPriceImport",
                "ElecPriceResidualLoad",
                "ElecPriceSMARD",
                "ElecPriceTibber",
            ],
            ProviderKind::ElecFee => &["ElecFeeFixed", "ElecFeeImport"],
            ProviderKind::FeedInTariff => &[
                "FeedInTariffAkkudoktor",
                "FeedInTariffDvhubOnline",
                "FeedInTariffEnergyCharts",
                "FeedInTariffFixed",
                "FeedInTariffImport",
                "FeedInTariffSMARD",
                "FeedInTariffTibber",
            ],
            ProviderKind::Load => &[
                "LoadAkkudoktor",
                "LoadAkkudoktorAdjusted",
                "LoadImport",
                "LoadVrm",
            ],
            ProviderKind::Weather => &["BrightSky", "ClearOutside", "WeatherImport", "OpenMeteo"],
            ProviderKind::PVForecast => &[
                "PVForecastAkkudoktor",
                "PVForecastAdaptiveAkkudoktor",
                "PVForecastForecastSolar",
                "PVForecastHomeAssistant",
                "PVForecastImport",
                "PVForecastPVLib",
                "PVForecastPVNode",
                "PVForecastSolcast",
                "PVForecastVrm",
            ],
        };
        ids.iter().map(|id| (*id).to_owned()).collect()
    }
}

/// The provider kinds by the name of their base class.
pub fn kind_of(name: &str) -> ProviderKind {
    [
        ProviderKind::ElecPrice,
        ProviderKind::ElecFee,
        ProviderKind::FeedInTariff,
        ProviderKind::Load,
        ProviderKind::Weather,
        ProviderKind::PVForecast,
    ]
    .into_iter()
    .find(|kind| kind.class_name() == name)
    .unwrap_or_else(|| panic!("no provider kind {name}"))
}

/// The classes of the crate, built once with [`RecordedIds`].
pub fn classes() -> &'static Classes {
    static CLASSES: OnceLock<Classes> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let ids: Arc<dyn PredictionProviderIds> = Arc::new(RecordedIds);
        Classes::new(&ids)
    })
}

/// The classes by name, for the golden form.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let classes = classes();
        let mut registry = Registry {
            omit_private: true,
            ..Registry::default()
        };
        registry.add(&classes.models.iter().collect::<Vec<_>>());
        let zones = &classes.energy_charts_bidding_zones;
        registry.enums.insert(zones.name.clone(), Arc::clone(zones));
        registry
    })
}

// --------------------------------------------------------------------------------------
// Models that wait for date fields
// --------------------------------------------------------------------------------------

/// Whether values of the type hold a model with a field of `DATE_FIELDS_WAITING`.
pub fn type_waits(annotation: &Type) -> bool {
    match annotation {
        Type::Model(class) => class_waits(class),
        Type::Optional(inner) | Type::List(inner) | Type::Set(inner) | Type::TupleOf(inner) => {
            type_waits(inner)
        }
        Type::Union(items) | Type::Tuple(items) => items.iter().any(type_waits),
        Type::Dict(key, value) => type_waits(key) || type_waits(value),
        Type::Annotated(inner, _) => type_waits(inner),
        _ => false,
    }
}

/// Whether the model leaves out a field of `DATE_FIELDS_WAITING`, itself or in a nested
/// model: its instances differ from the reference's.
pub fn class_waits(class: &ModelClass) -> bool {
    DATE_FIELDS_WAITING
        .iter()
        .any(|(model, _)| *model == class.name)
        || class
            .fields
            .iter()
            .any(|field| type_waits(&field.annotation))
}

/// The reason of a skipped call.
const WAITING: &str = "DATE FIELDS WAITING: the instance holds a time window sequence";

/// Whether a recorded outcome is a success (`{"ok": ...}`).
fn recorded_ok(call: &Call) -> bool {
    call.result()
        .and_then(|result| result.as_map().ok())
        .is_some_and(|map| map.contains_key("ok"))
}

// --------------------------------------------------------------------------------------
// Raised exceptions
// --------------------------------------------------------------------------------------

/// An exception that leaves a validation, by class and message.
#[derive(Debug)]
pub struct Raised {
    class: &'static str,
    message: String,
}

impl std::fmt::Display for Raised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl eos_numeric::PyException for Raised {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

/// The classes the validators of the crate let through.
const CLASSES: [&str; 8] = [
    "ValueError",
    "TypeError",
    "AttributeError",
    "OSError",
    "PermissionError",
    "FileNotFoundError",
    "NotADirectoryError",
    "ValidationError",
];

fn raised(error: &PyErrorValue) -> Raised {
    let class = CLASSES
        .into_iter()
        .find(|class| *class == error.class)
        .unwrap_or_else(|| panic!("an exception of class {}", error.class));
    Raised {
        class,
        message: error.message.clone(),
    }
}

// --------------------------------------------------------------------------------------
// The replays
// --------------------------------------------------------------------------------------

fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

/// `model_validate` (kind `python`, of the decoded value) or `model_validate_json`.
fn validated(class: &Arc<ModelClass>, data: &Golden, kind: &str) -> Result<Value, ModelError> {
    match kind {
        "python" => model::model_validate(class, &decode(data, registry()), None),
        "json" => model::model_validate_json(class, data.as_str().expect("JSON text"), None),
        other => panic!("unknown kind {other}"),
    }
}

/// Compares the outcome of a validation, or skips a success of a model that waits for
/// date fields after checking that the port succeeds too.
fn compare_validation(
    call: &Call,
    result: Result<Value, ModelError>,
    waits: bool,
    ok: impl Fn(&Value) -> Golden,
) -> Result<(), eos_parity::Mismatch> {
    if waits && recorded_ok(call) {
        assert!(
            result.is_ok(),
            "{}: the reference validates, the port does not: {result:?}",
            call.label
        );
        call.skip(WAITING);
        return Ok(());
    }
    match result {
        Ok(instance) => call.compare_result(Golden::map([("ok", ok(&instance))])),
        Err(ModelError::Validation(error)) => {
            call.compare_result(Golden::map([("error", error_outcome(&error))]))
        }
        Err(ModelError::Raised(error)) => call.compare_raised(&raised(&error)),
    }
}

/// Replays `validate(model, data, kind)`.
pub fn replay_validate(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let result = validated(class, call.arg("data")?, str_arg(call, "kind")?);
        report.add(compare_validation(
            call,
            result,
            class_waits(class),
            |instance| instance_outcome(instance, registry()),
        ));
    }
    report.finish();
    Ok(())
}

/// Replays `validate_field(model, field, value, kind)`: `{field: value}` validated, the
/// field alone compared.
pub fn replay_validate_field(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let field = str_arg(call, "field")?;
        if DATE_FIELDS_WAITING.contains(&(class.name.as_str(), field)) {
            call.skip("DATE FIELDS WAITING: the field is not declared");
            continue;
        }
        let value = call.arg("value")?;
        let result = match str_arg(call, "kind")? {
            "python" => {
                let mut data = Dict::new();
                data.insert(Value::from(field), decode(value, registry()));
                model::model_validate(class, &Value::Dict(data), None)
            }
            _ => model::model_validate_json(
                class,
                &format!("{{\"{field}\": {}}}", value.as_str()?),
                None,
            ),
        };
        let waits = class
            .field(field)
            .is_some_and(|declared| type_waits(&declared.annotation));
        report.add(compare_validation(call, result, waits, |instance| {
            let Value::Model(model) = instance else {
                panic!("not a model");
            };
            encode(model.get(field).expect("the field"))
        }));
    }
    report.finish();
    Ok(())
}

/// Replays `assign(model, data, field, value)`; a model that waits for date fields is
/// skipped (its state differs) after checking the kind of the outcome.
pub fn replay_assign(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let mut instance = validated(class, call.arg("data")?, "python").expect("valid data");
        let value = decode(call.arg("value")?, registry());
        let result = model::setattr(&mut instance, str_arg(call, "field")?, value);
        if class_waits(class) {
            let recorded = call
                .result()
                .and_then(|result| result.as_map().ok())
                .map(|map| map.contains_key("ok"));
            let actual = match &result {
                Ok(()) => Some(true),
                Err(ModelError::Validation(_)) => Some(false),
                Err(ModelError::Raised(_)) => None,
            };
            assert_eq!(recorded, actual, "{}: another outcome", call.label);
            call.skip(WAITING);
            continue;
        }
        let state = instance_outcome(&instance, registry());
        let outcome = match result {
            Ok(()) => Ok(Golden::map([("ok", Golden::Bool(true)), ("state", state)])),
            Err(ModelError::Validation(error)) => Ok(Golden::map([
                ("error", error_outcome(&error)),
                ("state", state),
            ])),
            Err(ModelError::Raised(error)) => Err(raised(&error)),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// Replays `dump(model, data, options)`: the overridden `model_dump` and
/// `model_dump_json` of `PydanticBaseModel` (`eos-coremodel`).
pub fn replay_dump(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        if class_waits(class) {
            call.skip(WAITING);
            continue;
        }
        let instance = validated(class, call.arg("data")?, "python").expect("valid data");
        let mut args = DumpArgs::default();
        let mut indent = None;
        for (key, value) in call.arg("options")?.as_map()? {
            match key.as_str() {
                "mode" => args.json_mode = value.as_str()? == "json",
                "indent" => indent = Some(Indent::Width(value.as_i64()?)),
                "by_alias" => args.options.by_alias = value.as_bool()?,
                "exclude_unset" => args.options.exclude_unset = value.as_bool()?,
                "exclude_defaults" => args.options.exclude_defaults = value.as_bool()?,
                "exclude_none" => args.options.exclude_none = value.as_bool()?,
                "include_computed_fields" => args.include_computed_fields = value.as_bool()?,
                "exclude_computed_fields" => {
                    args.exclude_computed_fields = Some(value.as_bool()?);
                }
                other => panic!("unknown option {other}"),
            }
        }
        let python = core::model_dump(&instance, &args).map(|value| encode(&value));
        let json = core::model_dump_json(&instance, &args, indent).map(Golden::Str);
        report.add(call.compare_result(Golden::map([
            ("python", attempt(python)),
            ("json", attempt(json)),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays `describe(model)`: the field descriptions, the configuration, the validators
/// and the docstring. The fields of a model that waits for date fields are compared
/// without the values of their factories (a factory of a nested model builds an
/// instance that differs).
pub fn replay_describe(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let Golden::Map(mut description) = common::describe::description(class) else {
            panic!("a description is a map");
        };
        let Some(Golden::List(fields)) = description.get("fields").cloned() else {
            panic!("a description has fields");
        };
        let without: Vec<Golden> = fields
            .into_iter()
            .map(|field| {
                let Golden::Map(mut field) = field else {
                    panic!("a field description is a map");
                };
                field.insert("factory", Golden::Null);
                Golden::Map(field)
            })
            .collect();
        description.insert("fields_without_factory_values", Golden::List(without));
        description.insert("doc", Golden::Str(class.doc.clone().unwrap_or_default()));
        if !class_waits(class) {
            report.add(call.compare_result(Golden::Map(description)));
            continue;
        }
        let declares_waiting = DATE_FIELDS_WAITING
            .iter()
            .any(|(model, _)| *model == class.name);
        for (key, value) in description.iter() {
            if key == "fields" || (declares_waiting && key == "fields_without_factory_values") {
                call.skip_result_entry(key, WAITING);
            } else {
                report.add(call.compare_result_entry(key, value.clone()));
            }
        }
    }
    report.finish();
    Ok(())
}

/// Replays `provider_ids(kind)` against [`RecordedIds`].
pub fn replay_provider_ids(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let ids = RecordedIds.prediction_provider_ids(kind_of(str_arg(call, "kind")?));
        report.add(call.compare_result(Golden::List(ids.into_iter().map(Golden::Str).collect())));
    }
    report.finish();
    Ok(())
}
