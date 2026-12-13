//! The replay of `parity/targets/providersettings.py`: the classes of the crate with a
//! stand-in of the provider ids, and one replay per recorded function.
//!
//! The golden form of values and outcomes is that of `eos-pydantic/tests/common`
//! (`parity/pydanticcodec.py`), which the test files include as `common`.

#![allow(dead_code)] // each test file uses some of them

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::{self as core, DumpArgs};
use eos_coremodel::pyjson::Indent;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_providersettings::seams::{
    AdapterProviderIds, HomeAssistantRuntime, HostResolver, PredictionProviderIds, ProviderKind,
    RecordAttributes, Seams,
};
use eos_providersettings::{Classes, DATE_FIELDS_WAITING, DATE_MODELS_WAITING};
use eos_pydantic::json::{self as pyjson, JsonValue};
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::serialize;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, PyErrorValue, Value};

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

/// `hasattr(DataRecord, key) or key in DataRecord.model_fields` as the case
/// `providersettings/record_attribute` recorded it for every name `hasattr` can find,
/// `False` for any other: a stand-in of the seam, checked against that case.
pub struct RecordedAttributes {
    answers: HashMap<String, Result<bool, PyErrorValue>>,
}

impl RecordedAttributes {
    /// The answers of the recording (read without registering its calls).
    fn load() -> Self {
        let case = Case::inspect("providersettings/record_attribute").expect("the golden case");
        let mut answers = HashMap::new();
        for call in &case.calls {
            let key = str_arg(call, "key").expect("a key").to_owned();
            let answer = match (call.result(), call.raised()) {
                (Some(result), _) => Ok(result.as_bool().expect("a bool")),
                (None, Some(raised)) => Err(PyErrorValue {
                    class: raised.kind.clone(),
                    message: raised.message.clone(),
                }),
                (None, None) => panic!("a call without outcome"),
            };
            answers.insert(key, answer);
        }
        Self { answers }
    }
}

impl RecordAttributes for RecordedAttributes {
    fn record_attribute(&self, key: &str) -> Result<bool, PyErrorValue> {
        self.answers.get(key).cloned().unwrap_or(Ok(false))
    }
}

/// The stand-in resolver of the recording (`parity/targets/providersettings.py:_Resolver`):
/// `localhost` in any case is `127.0.0.1`, every other name raises
/// `socket.gaierror(-2, "Name or service not known")`. No name leaves the machine.
pub struct StandInResolver;

impl HostResolver for StandInResolver {
    fn gethostbyname(&self, name: &str) -> Result<Option<String>, PyErrorValue> {
        if name.eq_ignore_ascii_case("localhost") {
            return Ok(Some("127.0.0.1".to_owned()));
        }
        Err(PyErrorValue {
            class: "gaierror".to_owned(),
            message: "[Errno -2] Name or service not known".to_owned(),
        })
    }
}

/// The ids of `adapter_providers()` in the reference, checked against the case
/// `providersettings/adapter_provider_ids`.
pub struct RecordedAdapterIds;

impl AdapterProviderIds for RecordedAdapterIds {
    fn adapter_provider_ids(&self) -> Vec<String> {
        vec!["HomeAssistant".to_owned(), "NodeRED".to_owned()]
    }
}

/// The Home Assistant runtime of the recording: no adapter state, no supervisor token,
/// so each computed field is `[]`.
pub struct NoHomeAssistant;

impl HomeAssistantRuntime for NoHomeAssistant {
    fn homeassistant_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }

    fn eos_solution_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }

    fn eos_device_instruction_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        Ok(Vec::new())
    }
}

/// The Home Assistant runtime of a scenario of the case
/// `providersettings/initialized_homeassistant`, as the real adapter answers it offline
/// (`parity/targets/providersettings.py:_initialized_outcome`): the stand-in entity
/// states without the `sensor.eos_` ones, sorted; `sensor.eos_` and each solution column,
/// sorted; `sensor.eos_` and each plan resource, sorted; or the `TypeError` of a provider
/// that is no `HomeAssistantAdapter`.
pub struct ScenarioHomeAssistant {
    scenario: String,
}

impl ScenarioHomeAssistant {
    /// The answers of `scenario` (`offline`, `runtime`, `wrong provider`).
    pub fn new(scenario: &str) -> Self {
        Self {
            scenario: scenario.to_owned(),
        }
    }

    fn answer(&self, runtime: &[&str]) -> Result<Vec<String>, PyErrorValue> {
        match self.scenario.as_str() {
            "offline" => Ok(Vec::new()),
            "runtime" => Ok(runtime.iter().map(|id| (*id).to_owned()).collect()),
            "wrong provider" => Err(PyErrorValue {
                class: "TypeError".to_owned(),
                message: "HomeAssistant provider must be a HomeAssistantAdapter".to_owned(),
            }),
            other => panic!("no scenario {other}"),
        }
    }
}

impl HomeAssistantRuntime for ScenarioHomeAssistant {
    fn homeassistant_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        self.answer(&["a.b", "sensor.pv"])
    }

    fn eos_solution_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        self.answer(&["sensor.eos_test_a", "sensor.eos_test_b"])
    }

    fn eos_device_instruction_entity_ids(&self) -> Result<Vec<String>, PyErrorValue> {
        self.answer(&["sensor.eos_abc", "sensor.eos_battery1"])
    }
}

/// `record_attribute` once `get_config` and `get_ems` are initialized: a name whose class
/// property raised before (`config`, `ems`, `ems_start_datetime`: "... access before
/// init.") is an attribute, every other name answers as [`RecordedAttributes`]. Checked
/// against the case `providersettings/initialized_record_attributes`.
pub struct InitializedAttributes;

impl RecordAttributes for InitializedAttributes {
    fn record_attribute(&self, key: &str) -> Result<bool, PyErrorValue> {
        recorded_attributes().record_attribute(key).or(Ok(true))
    }
}

/// The record stand-in, loaded once.
fn recorded_attributes() -> &'static Arc<RecordedAttributes> {
    static ATTRIBUTES: OnceLock<Arc<RecordedAttributes>> = OnceLock::new();
    ATTRIBUTES.get_or_init(|| Arc::new(RecordedAttributes::load()))
}

/// The classes of the crate, built once with the stand-ins of the seams.
pub fn classes() -> &'static Classes {
    static CLASSES: OnceLock<Classes> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let record_attributes: Arc<RecordedAttributes> = Arc::clone(recorded_attributes());
        Classes::new(&Seams {
            prediction_provider_ids: Arc::new(RecordedIds),
            record_attributes,
            host_resolver: Arc::new(StandInResolver),
            adapter_provider_ids: Arc::new(RecordedAdapterIds),
            homeassistant: Arc::new(NoHomeAssistant),
        })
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
        // `(str, Enum)` classes of the Node-RED hosts: `profilecurve.py:OutOfRangeBehavior`
        // and `NodeREDHost` of the recorder.
        for (name, members) in [
            (
                "OutOfRangeBehavior",
                vec![
                    ("CLAMP_TO_NEAREST", Value::from("clamp_to_nearest")),
                    ("REJECT", Value::from("reject")),
                ],
            ),
            (
                "NodeREDHost",
                vec![
                    ("BAD", Value::from("bad host")),
                    ("LOCAL", Value::from("localhost")),
                ],
            ),
        ] {
            registry.enums.insert(
                name.to_owned(),
                EnumClass::new(name, EnumKind::StrMixin, members),
            );
        }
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
/// model: its instances can differ from the reference's.
pub fn class_waits(class: &ModelClass) -> bool {
    declares_waiting(class)
        || class
            .fields
            .iter()
            .any(|field| type_waits(&field.annotation))
}

/// Whether the model itself leaves out a field of `DATE_FIELDS_WAITING`.
pub fn declares_waiting(class: &ModelClass) -> bool {
    DATE_FIELDS_WAITING
        .iter()
        .any(|(model, _)| *model == class.name)
}

/// Whether the value holds an instance of a model that leaves out a field of
/// `DATE_FIELDS_WAITING`: such an instance differs from the reference's (the field is
/// missing), an instance of the same class without one does not.
pub fn value_waits(value: &Value) -> bool {
    match value {
        Value::Model(model) => {
            declares_waiting(&model.class) || model.dict.iter().any(|(_, v)| value_waits(v))
        }
        Value::List(items) | Value::Tuple(items) => items.iter().any(value_waits),
        Value::Dict(dict) => dict.iter().any(|(_, v)| value_waits(v)),
        _ => false,
    }
}

/// Whether an input of the type reaches a field of `DATE_FIELDS_WAITING` (a key of a dict
/// validated as the model) or a model of `DATE_MODELS_WAITING` (a dict or an instance
/// validated as it): the port validates it otherwise than the reference.
pub fn input_waits(annotation: &Type, data: &Value) -> bool {
    match (annotation, data) {
        (Type::Model(class), Value::Dict(dict)) => {
            DATE_MODELS_WAITING.contains(&class.name.as_str())
                || dict.iter().any(|(key, value)| {
                    let Value::Str(key) = key else {
                        return false;
                    };
                    DATE_FIELDS_WAITING.contains(&(class.name.as_str(), key.as_str()))
                        || class
                            .field(key)
                            .is_some_and(|field| input_waits(&field.annotation, value))
                })
        }
        (Type::Model(class), Value::Model(_)) => DATE_MODELS_WAITING.contains(&class.name.as_str()),
        (Type::Optional(inner) | Type::Annotated(inner, _), _) => input_waits(inner, data),
        (Type::Union(items), _) => items.iter().any(|item| input_waits(item, data)),
        (
            Type::List(inner) | Type::Set(inner) | Type::TupleOf(inner),
            Value::List(items) | Value::Tuple(items),
        ) => items.iter().any(|item| input_waits(inner, item)),
        (Type::Dict(_, inner), Value::Dict(dict)) => {
            dict.iter().any(|(_, value)| input_waits(inner, value))
        }
        _ => false,
    }
}

/// The value of a JSON text as `json.loads` gives it, `None` for text that is no JSON.
fn json_loads(text: &str) -> Option<Value> {
    fn convert(json: &JsonValue) -> Value {
        match json {
            JsonValue::Null => Value::None,
            JsonValue::Bool(flag) => Value::Bool(*flag),
            JsonValue::Int(int) => Value::Int(int.clone()),
            JsonValue::Float(float) => Value::Float(*float),
            JsonValue::Str(text) => Value::Str(text.clone()),
            JsonValue::Array(items) => Value::List(items.iter().map(convert).collect()),
            JsonValue::Object(entries) => {
                let mut dict = Dict::new();
                for (key, value) in entries {
                    dict.insert(Value::from(key.as_str()), convert(value));
                }
                Value::Dict(dict)
            }
        }
    }
    pyjson::parse(text).ok().map(|json| convert(&json))
}

/// The input of a recorded call as a value: decoded (kind `python`) or parsed (`json`).
fn input_value(data: &Golden, kind: &str) -> Value {
    match kind {
        "python" => decode(data, registry()),
        _ => data
            .as_str()
            .ok()
            .and_then(json_loads)
            .unwrap_or(Value::None),
    }
}

/// The reason of a skipped call whose outcome holds an instance without its date field.
const WAITING: &str = "DATE FIELDS WAITING: the instance holds a model without its date field";

/// The reason of a skipped call whose input reaches a field or model that waits.
const WAITING_INPUT: &str =
    "DATE FIELDS WAITING: the input reaches a date field or a model the port does not declare";

/// The reason of a skipped assignment to the ClassVar `config` of a settings model.
const WAITING_CLASSVAR: &str = "WAITING (eos-pydantic): ClassVar metadata, the AttributeError \
     of an assignment to the ClassVar `config` of a settings model";

/// The entry `key` of a recorded result that is a dict.
fn recorded_entry<'a>(call: &'a Call, key: &str) -> Option<&'a Golden> {
    call.result()
        .and_then(|result| result.as_map().ok())
        .and_then(|map| map.get(key))
}

/// Whether a recorded value (a golden value, or the JSON text of a dump) holds a key
/// named as a field of `DATE_FIELDS_WAITING`.
fn holds_waiting_field(value: &Golden) -> bool {
    fn json_holds(json: &JsonValue) -> bool {
        match json {
            JsonValue::Array(items) => items.iter().any(json_holds),
            JsonValue::Object(entries) => entries
                .iter()
                .any(|(key, value)| is_waiting_name(key) || json_holds(value)),
            _ => false,
        }
    }
    match value {
        Golden::Map(map) => map
            .iter()
            .any(|(key, value)| is_waiting_name(key) || holds_waiting_field(value)),
        Golden::List(items) => items.iter().any(holds_waiting_field),
        Golden::Str(text) => pyjson::parse(text).is_ok_and(|json| json_holds(&json)),
        _ => false,
    }
}

/// Whether `name` is the name of a field of `DATE_FIELDS_WAITING`.
fn is_waiting_name(name: &str) -> bool {
    DATE_FIELDS_WAITING.iter().any(|(_, field)| *field == name)
}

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
const CLASSES: [&str; 11] = [
    "ValueError",
    "KeyError",
    "RuntimeError",
    "gaierror",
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
        "python" => model::model_validate(class, &with_private(decode(data, registry())), None),
        "json" => model::model_validate_json(class, data.as_str().expect("JSON text"), None),
        other => panic!("unknown kind {other}"),
    }
}

/// `value` with the private attributes of each model instance in it that has none: the
/// golden form leaves `__pydantic_private__` out (`omit_private`), and the hash of an EOS
/// model is that of its `_uuid` (any `_uuid` serves: the reference draws it at random).
fn with_private(value: Value) -> Value {
    match value {
        Value::Model(mut instance) => {
            if instance.private.is_none()
                && let Ok(Value::Model(fresh)) = model::model_construct(&instance.class, vec![])
            {
                instance.private = fresh.private;
            }
            instance.dict = instance
                .dict
                .into_iter()
                .map(|(name, item)| (name, with_private(item)))
                .collect();
            Value::Model(instance)
        }
        Value::List(items) => Value::List(items.into_iter().map(with_private).collect()),
        Value::Tuple(items) => Value::Tuple(items.into_iter().map(with_private).collect()),
        Value::Dict(dict) => {
            let mut filled = Dict::new();
            for (key, item) in dict.iter() {
                filled.insert(key.clone(), with_private(item.clone()));
            }
            Value::Dict(filled)
        }
        other => other,
    }
}

/// Compares the outcome of a validation, or skips a success that holds an instance of a
/// model without its date field after checking that the port succeeds too.
fn compare_validation(
    call: &Call,
    result: Result<Value, ModelError>,
    waits: impl Fn(&Value) -> bool,
    ok: impl Fn(&Value) -> Golden,
) -> Result<(), eos_parity::Mismatch> {
    if recorded_ok(call)
        && let Ok(instance) = &result
        && waits(instance)
    {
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
        let (data, kind) = (call.arg("data")?, str_arg(call, "kind")?);
        if input_waits(&Type::Model(Arc::clone(class)), &input_value(data, kind)) {
            call.skip(WAITING_INPUT);
            continue;
        }
        let result = validated(class, data, kind);
        report.add(compare_validation(call, result, value_waits, |instance| {
            instance_outcome(instance, registry())
        }));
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
        let kind = str_arg(call, "kind")?;
        let mut input = Dict::new();
        input.insert(Value::from(field), input_value(value, kind));
        if input_waits(&Type::Model(Arc::clone(class)), &Value::Dict(input)) {
            call.skip(WAITING_INPUT);
            continue;
        }
        let result = match kind {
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
        // Only the field is returned: the call waits when that value holds an instance
        // without its date field, not when another field of the instance does.
        let field_of = |instance: &Value| match instance {
            Value::Model(model) => model.get(field).cloned().expect("the field"),
            _ => panic!("not a model"),
        };
        report.add(compare_validation(
            call,
            result,
            |instance| value_waits(&field_of(instance)),
            |instance| encode(&field_of(instance)),
        ));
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
        let (data, field) = (call.arg("data")?, str_arg(call, "field")?);
        let value = decode(call.arg("value")?, registry());
        let reaches =
            |declared: &eos_pydantic::schema::ModelField| input_waits(&declared.annotation, &value);
        if input_waits(
            &Type::Model(Arc::clone(class)),
            &input_value(data, "python"),
        ) || DATE_FIELDS_WAITING.contains(&(class.name.as_str(), field))
            || class.field(field).is_some_and(reaches)
        {
            call.skip(WAITING_INPUT);
            continue;
        }
        if field == "config" && !PLAIN_MODELS.contains(&class.name.as_str()) {
            // WAITING (eos-pydantic): ClassVar metadata. `SettingsBaseModel.config` is a
            // ClassVar; Python raises AttributeError "'config' is a ClassVar of `X` and
            // cannot be set on an instance. ..." (recorded for every settings model), the
            // port has no ClassVar to name and answers as for any undeclared name.
            call.skip(WAITING_CLASSVAR);
            continue;
        }
        let mut instance = validated(class, data, "python").expect("valid data");
        let result = model::setattr(&mut instance, field, value);
        if value_waits(&instance) {
            // The state holds an instance without its date field; the outcome of the
            // assignment itself (an exception, the errors) does not.
            match result {
                Err(ModelError::Raised(error)) => report.add(call.compare_raised(&raised(&error))),
                Ok(()) => report.add(call.compare_result_entry("ok", Golden::Bool(true))),
                // The errors of a model validator hold the instance as their input.
                Err(ModelError::Validation(_))
                    if recorded_entry(call, "error").is_some_and(holds_waiting_field) =>
                {
                    call.skip_result_entry("error", WAITING);
                }
                Err(ModelError::Validation(error)) => {
                    report.add(call.compare_result_entry("error", error_outcome(&error)));
                }
            }
            if call.raised().is_none() {
                call.skip_result_entry("state", WAITING);
            }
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
        let data = call.arg("data")?;
        if input_waits(
            &Type::Model(Arc::clone(class)),
            &input_value(data, "python"),
        ) {
            call.skip(WAITING_INPUT);
            continue;
        }
        let instance = validated(class, data, "python").expect("valid data");
        let waits = value_waits(&instance);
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
        if PLAIN_MODELS.contains(&class.name.as_str()) {
            plain_dump(call, &instance, &args, &mut report)?;
            continue;
        }
        let python = core::model_dump(&instance, &args).map(|value| encode(&value));
        let json = core::model_dump_json(&instance, &args, indent).map(Golden::Str);
        if !waits {
            report.add(call.compare_result(Golden::map([
                ("python", attempt(python)),
                ("json", attempt(json)),
            ])));
            continue;
        }
        // The instance lacks a date field: a dump is compared where the recorded one holds
        // no such field (left out by `exclude_unset` or `exclude_defaults`, or an
        // exception), skipped where it holds one.
        for (key, actual) in [("python", attempt(python)), ("json", attempt(json))] {
            if recorded_entry(call, key).is_some_and(holds_waiting_field) {
                call.skip_result_entry(key, WAITING);
            } else {
                report.add(call.compare_result_entry(key, actual));
            }
        }
    }
    report.finish();
    Ok(())
}

/// The models that are plain pydantic `BaseModel`s, without the dumps of
/// `PydanticBaseModel` (`measurement/household.py`).
const PLAIN_MODELS: [&str; 2] = ["HouseholdInput", "HouseholdSettings"];

/// The reason of a dump entry skipped for a keyword the plain `BaseModel` method does not
/// take.
const PLAIN_KEYWORD: &str = "a keyword the plain BaseModel dump does not take: the TypeError \
     of the Python call, no behaviour of the model";

/// The dumps of a plain `BaseModel` (`eos_pydantic::serialize`): `model_dump` takes no
/// `include_computed_fields`, `model_dump_json` neither that nor `mode`.
fn plain_dump(
    call: &Call,
    instance: &Value,
    args: &DumpArgs,
    report: &mut Report,
) -> Result<(), Error> {
    let options = call.arg("options")?.as_map()?;
    let computed = options.contains_key("include_computed_fields");
    let mut dump = args.options.clone();
    dump.exclude_computed_fields = args.exclude_computed_fields.unwrap_or(false);
    if computed {
        call.skip_result_entry("python", PLAIN_KEYWORD);
    } else {
        let python = if args.json_mode {
            serialize::model_dump_json_mode(instance, &dump)
        } else {
            serialize::model_dump(instance, &dump)
        };
        report
            .add(call.compare_result_entry("python", attempt(python.map(|value| encode(&value)))));
    }
    if computed || options.contains_key("mode") {
        call.skip_result_entry("json", PLAIN_KEYWORD);
    } else {
        let width = options.get("indent").map(Golden::as_usize).transpose()?;
        let json = serialize::model_dump_json(instance, &dump, width);
        report.add(call.compare_result_entry("json", attempt(json.map(Golden::Str))));
    }
    Ok(())
}

/// The validator lists of the reference that name a validator the port leaves out with
/// its date field: `PresenceZoneSettings._valid_windows`, `PresenceAbsence.validate_period`.
const WAITING_VALIDATORS: [(&str, &str); 2] = [
    ("PresenceZoneSettings", "field_validators"),
    ("PresenceAbsence", "model_validators"),
];

/// Whether a factory of the model builds a value that holds an instance without its date
/// field (the fixed price settings that `ElecPriceCommonSettings` nests).
fn factory_waits(class: &ModelClass) -> bool {
    class.fields.iter().any(|field| match &field.field.default {
        eos_pydantic::schema::Default::Factory(factory, _) => {
            factory().is_ok_and(|value| value_waits(&value))
        }
        _ => false,
    })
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
        // The target leaves the fields of `DATE_FIELDS_WAITING` out of
        // `fields_without_factory_values`. `fields` differs where the model leaves out such
        // a field or a factory builds an instance without one; a validator list where it
        // names a validator of the reference that waits (`// WAITING` at its place).
        let fields_wait = declares_waiting(class) || factory_waits(class);
        for (key, value) in description.iter() {
            let waits = match key.as_str() {
                "fields" => fields_wait,
                "field_validators" | "model_validators" => {
                    WAITING_VALIDATORS.contains(&(class.name.as_str(), key.as_str()))
                }
                _ => false,
            };
            if waits {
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

/// Replays `record_attribute(key)` against [`RecordedAttributes`].
pub fn replay_record_attribute(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    let attributes = recorded_attributes();
    for call in &Case::load(name)?.calls {
        let answer = attributes.record_attribute(str_arg(call, "key")?);
        report.add(call.compare_outcome(answer.map(Golden::Bool).map_err(|error| raised(&error))));
    }
    report.finish();
    Ok(())
}

/// Replays `adapter_provider_ids()` against [`RecordedAdapterIds`].
pub fn replay_adapter_provider_ids(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let ids = RecordedAdapterIds.adapter_provider_ids();
        report.add(call.compare_result(Golden::List(ids.into_iter().map(Golden::Str).collect())));
    }
    report.finish();
    Ok(())
}

/// `sign * 10**exponent` of the arguments of a power call.
fn power_value(call: &Call) -> Result<Value, Error> {
    let exponent = u32::try_from(call.arg("exponent")?.as_i64()?).expect("an exponent");
    let power = num_bigint::BigInt::from(10_u8).pow(exponent) * call.arg("sign")?.as_i64()?;
    Ok(Value::Int(eos_pydantic::value::Int::from_big(power)))
}

/// A dict of str keys.
pub fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `HouseholdSettings(topology="direct", inputs=[HouseholdInput(key="site", branch="main",
/// role="site")])` with `value` assigned to `field` of the household (`topology`, `inputs`)
/// or of its input, as the recorder's `_reused_households` and `unformatted` build it.
///
/// # Panics
///
/// If the household does not validate or an assignment raises (neither validates on
/// assignment).
pub fn household_with(field: &str, value: Value) -> Value {
    let validate = |name: &str, data: &Value| {
        model::model_validate(registry().model(name), data, None).expect("valid data")
    };
    let mut item = validate(
        "HouseholdInput",
        &str_dict(vec![
            ("key", Value::from("site")),
            ("branch", Value::from("main")),
            ("role", Value::from("site")),
        ]),
    );
    let mut household = validate(
        "HouseholdSettings",
        &str_dict(vec![
            ("topology", Value::from("direct")),
            ("inputs", Value::List(vec![item.clone()])),
        ]),
    );
    if matches!(field, "topology" | "inputs") {
        model::setattr(&mut household, field, value).expect("no validate_assignment");
    } else {
        model::setattr(&mut item, field, value).expect("no validate_assignment");
        model::setattr(&mut household, "inputs", Value::List(vec![item]))
            .expect("no validate_assignment");
    }
    household
}

/// `household` validated as `model` does it in `unformatted` of the recorder:
/// `HouseholdSettings.model_validate(household)` or
/// `MeasurementCommonSettings(household=household, load_emr_keys=["site"])`.
pub fn validate_household(model_name: &str, household: Value) -> Result<Value, ModelError> {
    let data = if model_name == "HouseholdSettings" {
        household
    } else {
        str_dict(vec![
            ("household", household),
            ("load_emr_keys", Value::List(vec![Value::from("site")])),
        ])
    };
    model::model_validate(registry().model(model_name), &data, None)
}

/// Replays `unformatted(model, field, exponent, tuples)`: `10**exponent` in `tuples`
/// one-tuples, built here as there. A `KeyError` whose argument `repr` cannot write
/// carries the exception of `repr` after `UNFORMATTED_ARGUMENT` (Python raises it from
/// `str()` of the `KeyError`): its class and that exception are compared.
pub fn replay_unformatted(name: &str) -> Result<(), Error> {
    use eos_providersettings::measurement::household::UNFORMATTED_ARGUMENT;
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let exponent = u32::try_from(call.arg("exponent")?.as_i64()?).expect("an exponent");
        let mut value = Value::Int(eos_pydantic::value::Int::from_big(
            num_bigint::BigInt::from(10_u8).pow(exponent),
        ));
        for _ in 0..call.arg("tuples")?.as_i64()? {
            value = Value::Tuple(vec![value]);
        }
        let household = household_with(str_arg(call, "field")?, value);
        let outcome = match validate_household(str_arg(call, "model")?, household) {
            Ok(_) => Golden::map([("ok", Golden::Bool(true))]),
            Err(ModelError::Validation(error)) => Golden::map([(
                "errors",
                Golden::List(
                    error
                        .errors
                        .iter()
                        .map(|line| {
                            Golden::List(vec![
                                Golden::Str(line.kind.type_name.clone()),
                                Golden::List(
                                    line.loc
                                        .iter()
                                        .map(|part| Golden::Str(part.to_string()))
                                        .collect(),
                                ),
                                Golden::Str(line.kind.message(error.input_type)),
                            ])
                        })
                        .collect(),
                ),
            )]),
            Err(ModelError::Raised(error)) => {
                match error.message.strip_prefix(UNFORMATTED_ARGUMENT) {
                    Some(failure) => {
                        let (class, message) =
                            failure.split_once(": ").expect("<class>: <message>");
                        Golden::map([
                            ("raised", Golden::Str(error.class.clone())),
                            (
                                "str_raises",
                                Golden::List(vec![
                                    Golden::Str(class.into()),
                                    Golden::Str(message.into()),
                                ]),
                            ),
                        ])
                    }
                    None => Golden::map([
                        ("raised", Golden::Str(error.class.clone())),
                        ("message", Golden::Str(error.message.clone())),
                    ]),
                }
            }
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// Replays `validate_power(model, field, exponent, sign)`: `{field: sign * 10**exponent}`.
pub fn replay_validate_power(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let mut data = Dict::new();
        data.insert(Value::from(str_arg(call, "field")?), power_value(call)?);
        let result = model::model_validate(class, &Value::Dict(data), None);
        report.add(compare_validation(call, result, value_waits, |instance| {
            instance_outcome(instance, registry())
        }));
    }
    report.finish();
    Ok(())
}

/// Replays `assign_power(model, field, exponent, sign)`: the assignment to a default
/// instance.
pub fn replay_assign_power(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let mut instance =
            model::model_validate(class, &Value::Dict(Dict::new()), None).expect("a default");
        let result = model::setattr(&mut instance, str_arg(call, "field")?, power_value(call)?);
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

/// Replays `computed(model, data)`: each computed field of the validated instance on its
/// own. The computed fields read no date field, so an instance that lacks one is compared.
pub fn replay_computed(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let data = call.arg("data")?;
        if input_waits(
            &Type::Model(Arc::clone(class)),
            &input_value(data, "python"),
        ) {
            call.skip(WAITING_INPUT);
            continue;
        }
        let Value::Model(instance) = validated(class, data, "python").expect("valid data") else {
            panic!("not a model");
        };
        let entries: Vec<(String, Golden)> = class
            .computed
            .iter()
            .map(|field| {
                let value = (field.func)(&instance).map(|value| encode(&value));
                (field.name.clone(), common::attempt_py(value))
            })
            .collect();
        report.add(call.compare_result(Golden::map(entries)));
    }
    report.finish();
    Ok(())
}

/// Replays `initialized("record attributes")`: per key, `record_attribute` and the
/// validation of a channel of that key against [`InitializedAttributes`].
pub fn replay_initialized_record_attributes(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    let classes = classes();
    let model = |name: &str| classes.model(name).expect("a model class");
    let attributes: Arc<dyn RecordAttributes> = Arc::new(InitializedAttributes);
    let settings = eos_providersettings::measurement::measurement::measurement_common_settings(
        model("MeasurementChannelSettings"),
        model("HouseholdSettings"),
        &attributes,
    );
    for call in &Case::load(name)?.calls {
        let recorded = call.result().expect("a result").as_map()?;
        for key in recorded.keys() {
            let answer = attributes.record_attribute(key).map(Golden::Bool);
            let mut channels = Dict::new();
            let mut meter = Dict::new();
            meter.insert(Value::from("quantity"), Value::from("cumulative_energy"));
            meter.insert(Value::from("unit"), Value::from("kWh"));
            let meter = Value::Dict(meter);
            channels.insert(Value::from(key.as_str()), meter);
            let mut data = Dict::new();
            data.insert(Value::from("channels"), Value::Dict(channels));
            let channel = match model::model_validate(&settings, &Value::Dict(data), None) {
                Ok(instance) => Golden::map([("ok", instance_outcome(&instance, registry()))]),
                Err(ModelError::Validation(error)) => {
                    Golden::map([("error", error_outcome(&error))])
                }
                Err(ModelError::Raised(error)) => Golden::map([(
                    "raised",
                    Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
                )]),
            };
            report.add(call.compare_result_entry(
                key,
                Golden::map([
                    ("record_attribute", common::attempt_py(answer)),
                    ("channel", channel),
                ]),
            ));
        }
    }
    report.finish();
    Ok(())
}

/// Replays `initialized(scenario)` of the Home Assistant settings: the computed fields of
/// a class built with [`ScenarioHomeAssistant`] of the scenario.
pub fn replay_initialized_homeassistant(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let runtime: Arc<dyn HomeAssistantRuntime> =
            Arc::new(ScenarioHomeAssistant::new(str_arg(call, "scenario")?));
        let class =
            eos_providersettings::adapter::homeassistant::home_assistant_adapter_common_settings(
                &runtime,
            );
        let Value::Model(instance) =
            model::model_validate(&class, &Value::Dict(Dict::new()), None).expect("a default")
        else {
            panic!("not a model");
        };
        let entries: Vec<(String, Golden)> = class
            .computed
            .iter()
            .map(|field| {
                let value = (field.func)(&instance).map(|value| encode(&value));
                (field.name.clone(), common::attempt_py(value))
            })
            .collect();
        report.add(call.compare_result(Golden::map(entries)));
    }
    report.finish();
    Ok(())
}

/// Replays `normalize(data)`: `normalize_akkudoktor_settings` called directly.
pub fn replay_normalize(name: &str) -> Result<(), Error> {
    use eos_providersettings::prediction::pvforecastakkudoktorlocal::normalize_akkudoktor_settings;
    use eos_pydantic::validate::FnError;
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let data = decode(call.arg("data")?, registry());
        let outcome = normalize_akkudoktor_settings(&data)
            .map(|value| encode(&value))
            .map_err(|error| match error {
                FnError::Value(message) => PyErrorValue {
                    class: "ValueError".to_owned(),
                    message,
                },
                FnError::Other(error) => error,
                other => panic!("an error of another kind: {other:?}"),
            });
        report.add(call.compare_result(common::attempt_py(outcome)));
    }
    report.finish();
    Ok(())
}
