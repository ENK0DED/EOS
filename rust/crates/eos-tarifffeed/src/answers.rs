//! The answers of the services as the feed-in tariff providers validate them: the
//! `PydanticBaseModel`s and `_validate_data` of `prediction/elecpriceenergycharts.py`
//! (`EnergyChartsElecPrice`), `prediction/elecpriceakkudoktor.py` (`AkkudoktorElecPrice`)
//! and `prediction/elecpricetibber.py` (`TibberGraphQLResponse`), which the feed-in
//! tariff providers call.
//!
//! The models are classes of `eos-pydantic`, so an answer is refused where pydantic
//! refuses it, with the text `_validate_data` builds from the errors:
//! `Field: <loc joined by " -> ">\nError: <msg>\nType: <type>\n` per error. The validated
//! answer is read into the plain structs of this module.
//!
//! WAITING (eos-pricefeed): the electricity price providers own these models; once
//! `eos-pricefeed` has them, this module uses those.

use std::sync::{Arc, OnceLock};

use eos_data::DataError;
use eos_pydantic::errors::{LocItem, ValidationError};
use eos_pydantic::model::{Error as ModelError, model_validate_json};
use eos_pydantic::schema::{Config, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Int, ModelInstance, Value};

use crate::common::Result;

/// The configuration of `PydanticBaseModel` (`core/pydantic.py`).
fn base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

fn model(name: &str, module: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .module(module)
        .qualname(name)
        .config(base_config())
}

fn list_of(item: Type) -> Type {
    Type::List(Box::new(item))
}

fn empty_list() -> Field {
    Field::factory("list", || Value::List(Vec::new()))
}

/// `AkkudoktorElecPrice` with `AkkudoktorElecPriceMeta` and `AkkudoktorElecPriceValue`.
fn akkudoktor_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        const MODULE: &str = "akkudoktoreos.prediction.elecpriceakkudoktor";
        let meta = model("AkkudoktorElecPriceMeta", MODULE)
            .field("start_timestamp", Type::Str, Field::required())
            .field("end_timestamp", Type::Str, Field::required())
            .field("start", Type::Str, Field::required())
            .field("end", Type::Str, Field::required())
            .build();
        let value = model("AkkudoktorElecPriceValue", MODULE)
            .field("start_timestamp", Type::Int, Field::required())
            .field("end_timestamp", Type::Int, Field::required())
            .field("start", Type::Str, Field::required())
            .field("end", Type::Str, Field::required())
            .field("marketprice", Type::Float, Field::required())
            .field("unit", Type::Str, Field::required())
            .field("marketpriceEurocentPerKWh", Type::Float, Field::required())
            .build();
        model("AkkudoktorElecPrice", MODULE)
            .field("meta", Type::Model(meta), Field::required())
            .field("values", list_of(Type::Model(value)), Field::required())
            .build()
    })
}

/// `TibberGraphQLResponse` and the models it holds.
fn tibber_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        const MODULE: &str = "akkudoktoreos.prediction.elecpricetibber";
        let point = model("TibberPricePoint", MODULE)
            .field("startsAt", Type::Str, Field::required())
            .field("total", Type::Float, Field::required())
            .field(
                "energy",
                Type::Optional(Box::new(Type::Float)),
                Field::default(Value::None),
            )
            .build();
        let points = || list_of(Type::Model(point.clone()));
        let connection = model("TibberPriceConnection", MODULE)
            .field("nodes", points(), empty_list())
            .build();
        let info = model("TibberPriceInfo", MODULE)
            .field("today", points(), empty_list())
            .field("tomorrow", points(), empty_list())
            .build();
        let subscription = model("TibberSubscription", MODULE)
            .field(
                "priceInfo",
                Type::Optional(Box::new(Type::Model(info))),
                Field::default(Value::None),
            )
            .field(
                "priceInfoRange",
                Type::Optional(Box::new(Type::Model(connection))),
                Field::default(Value::None),
            )
            .build();
        let home = model("TibberHome", MODULE)
            .field("id", Type::Str, Field::required())
            .field(
                "currentSubscription",
                Type::Optional(Box::new(Type::Model(subscription))),
                Field::default(Value::None),
            )
            .build();
        let viewer = model("TibberViewer", MODULE)
            .field("homes", list_of(Type::Model(home)), empty_list())
            .build();
        let data = model("TibberData", MODULE)
            .field("viewer", Type::Model(viewer), Field::required())
            .build();
        let error = model("TibberGraphQLError", MODULE)
            .field("message", Type::Str, Field::required())
            .build();
        model("TibberGraphQLResponse", MODULE)
            .field(
                "data",
                Type::Optional(Box::new(Type::Model(data))),
                Field::default(Value::None),
            )
            .field(
                "errors",
                Type::Optional(Box::new(list_of(Type::Model(error)))),
                Field::default(Value::None),
            )
            .build()
    })
}

/// The text `_validate_data` builds from a `ValidationError`.
fn schema_error(error: &ValidationError, service: &str, module: &'static str) -> DataError {
    let mut text = String::new();
    for line in &error.errors {
        let field = line
            .loc
            .iter()
            .map(|item| match item {
                LocItem::Str(s) => s.clone(),
                LocItem::Int(i) => i.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" -> ");
        text.push_str(&format!(
            "Field: {field}\nError: {}\nType: {}\n",
            line.kind.message(error.input_type),
            line.kind.type_name
        ));
    }
    eos_log::error!(module, "{service} schema change: {text}");
    DataError::value(text)
}

/// `Model.model_validate_json(content)` with the refusal of `_validate_data`.
/// `service` and `module` are those of the message about an unexpected answer.
fn validate(
    class: &Arc<ModelClass>,
    content: &[u8],
    service: &str,
    module: &'static str,
) -> Result<ModelInstance> {
    // pydantic reads the bytes; a body that is no UTF-8 is refused here with a text of the
    // port (`json_invalid` in the reference).
    crate::common::check_body(content)?;
    let Ok(text) = std::str::from_utf8(content) else {
        return Err(DataError::value(
            "Field: \nError: Invalid JSON: the answer is not UTF-8\nType: json_invalid\n",
        ));
    };
    match model_validate_json(class, text, None) {
        Ok(Value::Model(instance)) => Ok(*instance),
        Ok(_) => Err(DataError::runtime("model_validate_json returned no model")),
        Err(ModelError::Validation(error)) => Err(schema_error(&error, service, module)),
        Err(ModelError::Raised(error)) => Err(DataError::new(&error.class, error.message)),
    }
}

fn field<'a>(instance: &'a ModelInstance, name: &str) -> &'a Value {
    instance
        .dict
        .iter()
        .find(|(key, _)| key == name)
        .map_or(&Value::None, |(_, value)| value)
}

fn list(value: &Value) -> &[Value] {
    match value {
        Value::List(items) => items,
        _ => &[],
    }
}

fn float(value: &Value) -> f64 {
    match value {
        Value::Float(f) => *f,
        _ => f64::NAN,
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::Str(s) => s.clone(),
        _ => String::new(),
    }
}

fn sub_model(value: &Value) -> Option<&ModelInstance> {
    match value {
        Value::Model(instance) => Some(instance),
        _ => None,
    }
}

/// An int of `unix_seconds`: 64 bits, or one beyond them.
#[derive(Clone, Debug, PartialEq)]
pub enum UnixSeconds {
    /// An int of 64 bits.
    Int(i64),
    /// An int beyond 64 bits (its decimal text), which no date holds.
    Big(String),
}

/// `EnergyChartsElecPrice`: the fields the provider reads.
#[derive(Clone, Debug, PartialEq)]
pub struct EnergyChartsElecPrice {
    /// `unix_seconds`.
    pub unix_seconds: Vec<UnixSeconds>,
    /// `price` (EUR/MWh).
    pub price: Vec<f64>,
}

/// `ElecPriceEnergyCharts._validate_data(content)`, without the slots that have no price.
///
/// # Errors
///
/// `ValueError` with the text of the validation errors.
pub fn validate_energy_charts(content: &[u8]) -> Result<EnergyChartsElecPrice> {
    let instance = validate(
        eos_pricefeed::elecpriceenergycharts::energy_charts_class(),
        content,
        "Energy-Charts",
        "prediction.elecpriceenergycharts",
    )?;
    let unix_seconds = list(field(&instance, "unix_seconds"))
        .iter()
        .map(|value| match value {
            Value::Int(Int::Small(i)) => UnixSeconds::Int(*i),
            Value::Int(Int::Big(b)) => UnixSeconds::Big(b.to_string()),
            _ => UnixSeconds::Big(String::new()),
        })
        .collect();
    let price = list(field(&instance, "price")).iter().map(float).collect();
    Ok(EnergyChartsElecPrice {
        unix_seconds,
        price,
    })
}

/// One `AkkudoktorElecPriceValue`: the fields the provider reads.
#[derive(Clone, Debug, PartialEq)]
pub struct AkkudoktorValue {
    /// `start`: the start of the hour as text.
    pub start: String,
    /// `marketprice` (EUR/MWh).
    pub marketprice: f64,
}

/// `ElecPriceAkkudoktor._validate_data(content)`: the values.
///
/// # Errors
///
/// `ValueError` with the text of the validation errors.
pub fn validate_akkudoktor(content: &[u8]) -> Result<Vec<AkkudoktorValue>> {
    let instance = validate(
        akkudoktor_class(),
        content,
        "Akkudoktor",
        "prediction.elecpriceakkudoktor",
    )?;
    Ok(list(field(&instance, "values"))
        .iter()
        .filter_map(sub_model)
        .map(|value| AkkudoktorValue {
            start: text(field(value, "start")),
            marketprice: float(field(value, "marketprice")),
        })
        .collect())
}

/// `TibberPricePoint`.
#[derive(Clone, Debug, PartialEq)]
pub struct TibberPricePoint {
    /// `startsAt`.
    pub starts_at: String,
    /// `total` (EUR/kWh).
    pub total: f64,
    /// `energy` (EUR/kWh), the spot price component.
    pub energy: Option<f64>,
}

/// `TibberSubscription`.
#[derive(Clone, Debug, PartialEq)]
pub struct TibberSubscription {
    /// `priceInfo.today` and `priceInfo.tomorrow`, `None` without `priceInfo`.
    pub price_info: Option<(Vec<TibberPricePoint>, Vec<TibberPricePoint>)>,
    /// `priceInfoRange.nodes`, `None` without `priceInfoRange`.
    pub price_info_range: Option<Vec<TibberPricePoint>>,
}

/// `TibberHome`.
#[derive(Clone, Debug, PartialEq)]
pub struct TibberHome {
    /// `id`.
    pub id: String,
    /// `currentSubscription`.
    pub current_subscription: Option<TibberSubscription>,
}

/// `TibberGraphQLResponse` after `_validate_data`: `data.viewer.homes`, `None` without
/// `data`.
#[derive(Clone, Debug, PartialEq)]
pub struct TibberResponse {
    /// `data.viewer.homes`.
    pub homes: Option<Vec<TibberHome>>,
}

fn tibber_points(value: &Value) -> Vec<TibberPricePoint> {
    list(value)
        .iter()
        .filter_map(sub_model)
        .map(|point| TibberPricePoint {
            starts_at: text(field(point, "startsAt")),
            total: float(field(point, "total")),
            energy: match field(point, "energy") {
                Value::Float(f) => Some(*f),
                _ => None,
            },
        })
        .collect()
}

fn tibber_subscription(instance: &ModelInstance) -> TibberSubscription {
    TibberSubscription {
        price_info: sub_model(field(instance, "priceInfo")).map(|info| {
            (
                tibber_points(field(info, "today")),
                tibber_points(field(info, "tomorrow")),
            )
        }),
        price_info_range: sub_model(field(instance, "priceInfoRange"))
            .map(|range| tibber_points(field(range, "nodes"))),
    }
}

/// The module that validates the answers of Tibber.
const TIBBER: &str = "prediction.elecpricetibber";

/// `ElecPriceTibber._validate_data(content)`.
///
/// # Errors
///
/// `ValueError` with the text of the validation errors, or `Tibber GraphQL error: <the
/// messages joined by "; ">` for an answer with errors.
pub fn validate_tibber(content: &[u8]) -> Result<TibberResponse> {
    let instance = validate(tibber_class(), content, "Tibber", TIBBER)?;
    let errors = list(field(&instance, "errors"));
    if !errors.is_empty() {
        let messages: Vec<String> = errors
            .iter()
            .filter_map(sub_model)
            .map(|error| text(field(error, "message")))
            .collect();
        let text = format!("Tibber GraphQL error: {}", messages.join("; "));
        eos_log::error!(TIBBER, "{text}");
        return Err(DataError::value(text));
    }
    let homes = sub_model(field(&instance, "data")).map(|data| {
        sub_model(field(data, "viewer"))
            .map(|viewer| {
                list(field(viewer, "homes"))
                    .iter()
                    .filter_map(sub_model)
                    .map(|home| TibberHome {
                        id: text(field(home, "id")),
                        current_subscription: sub_model(field(home, "currentSubscription"))
                            .map(tibber_subscription),
                    })
                    .collect()
            })
            .unwrap_or_default()
    });
    Ok(TibberResponse { homes })
}
