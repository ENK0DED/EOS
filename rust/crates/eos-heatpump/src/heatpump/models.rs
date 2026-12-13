//! The models of `akkudoktoreos/devices/heatpump.py` as typed structs, the checks of their
//! model validators, and [`Validated`], an instance built as the reference builds it.
//!
//! A struct holds what an instance of its class holds: a validated instance always, and one
//! that `model_construct` built where its attributes have the types of the fields (a NaN,
//! an infinity, a negative number, a broken order or a duplicate the validators would
//! refuse). [`FromInstance::from_instance`] reads an instance; it refuses with
//! [`Error::Unported`] an instance without a field or with an attribute of another type
//! (`model_construct(cop="x")`), which Python would compute with as it is.

use std::sync::Arc;

use eos_coremodel::pysort;
use eos_pydantic::model;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Dict, ModelInstance, Value};
use eos_time::pystr;

use super::classes;
use crate::error::{Error, Result};

// --------------------------------------------------------------------------------------
// Reading an instance
// --------------------------------------------------------------------------------------

/// A typed struct read from an instance of its pydantic class.
pub trait FromInstance: Sized {
    /// The class of the struct.
    fn class() -> &'static Arc<ModelClass>;

    /// Reads an instance of the class (validated or built by `model_construct`).
    ///
    /// # Errors
    ///
    /// [`Error::Unported`] for a value that is no instance of the class, an instance without
    /// a field, or an attribute of a type the struct does not hold.
    fn from_instance(value: &Value) -> Result<Self>;

    /// The fields of the struct in the order of the class, as an instance holds them.
    fn fields(&self) -> Vec<(&'static str, Value)>;

    /// An instance of the class with the values of the struct and every field set, as
    /// `model_construct(**fields)` builds it (no validation; a new private `_uuid`).
    ///
    /// # Errors
    ///
    /// What a factory of a private attribute raises (the `_uuid` factory does not).
    fn to_instance(&self) -> Result<Value> {
        let class = Self::class();
        let dict: Vec<(String, Value)> = self
            .fields()
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect();
        let fields_set = dict.iter().map(|(name, _)| name.clone()).collect();
        let private = if class.private.is_empty() {
            None
        } else {
            let mut values = Vec::with_capacity(class.private.len());
            for (name, factory) in &class.private {
                values.push((
                    name.clone(),
                    factory().map_err(|e| Error::from(model::Error::Raised(e)))?,
                ));
            }
            Some(values)
        };
        Ok(Value::Model(Box::new(ModelInstance {
            class: Arc::clone(class),
            dict,
            fields_set,
            extra: None,
            private,
        })))
    }

    /// The fields as a dict of keywords (`Cls(**dict)`), the models nested as instances.
    fn to_dict(&self) -> Value {
        Value::Dict(Dict::from_str_pairs(
            self.fields()
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        ))
    }
}

/// The fields of an instance, for the readers below.
struct Fields<'a> {
    model: &'a ModelInstance,
}

impl<'a> Fields<'a> {
    fn of(value: &'a Value, class: &Arc<ModelClass>) -> Result<Self> {
        match value {
            Value::Model(model) if Arc::ptr_eq(&model.class, class) => Ok(Self { model }),
            other => Err(Error::Unported(format!(
                "{} is no instance of {}",
                other.type_name(),
                class.name
            ))),
        }
    }

    fn get(&self, name: &str) -> Result<&'a Value> {
        self.model.get(name).ok_or_else(|| {
            Error::Unported(format!(
                "an instance of {} without the field {name}",
                self.model.class.name
            ))
        })
    }

    fn refuse(&self, name: &str, value: &Value) -> Error {
        Error::Unported(format!(
            "{}.{name} holds a {}, which the typed struct does not hold",
            self.model.class.name,
            value.type_name()
        ))
    }

    fn float(&self, name: &str) -> Result<f64> {
        match self.get(name)? {
            Value::Float(value) => Ok(*value),
            other => Err(self.refuse(name, other)),
        }
    }

    fn optional_float(&self, name: &str) -> Result<Option<f64>> {
        match self.get(name)? {
            Value::None => Ok(None),
            Value::Float(value) => Ok(Some(*value)),
            other => Err(self.refuse(name, other)),
        }
    }

    fn bool(&self, name: &str) -> Result<bool> {
        match self.get(name)? {
            Value::Bool(value) => Ok(*value),
            other => Err(self.refuse(name, other)),
        }
    }

    fn optional_bool(&self, name: &str) -> Result<Option<bool>> {
        match self.get(name)? {
            Value::None => Ok(None),
            Value::Bool(value) => Ok(Some(*value)),
            other => Err(self.refuse(name, other)),
        }
    }

    fn str(&self, name: &str) -> Result<String> {
        match self.get(name)? {
            Value::Str(value) => Ok(value.clone()),
            other => Err(self.refuse(name, other)),
        }
    }

    fn optional_str(&self, name: &str) -> Result<Option<String>> {
        match self.get(name)? {
            Value::None => Ok(None),
            Value::Str(value) => Ok(Some(value.clone())),
            other => Err(self.refuse(name, other)),
        }
    }

    /// A tuple (or a list of a constructed instance).
    fn items(&self, name: &str) -> Result<&'a [Value]> {
        match self.get(name)? {
            Value::Tuple(items) | Value::List(items) => Ok(items),
            other => Err(self.refuse(name, other)),
        }
    }

    fn strs(&self, name: &str) -> Result<Vec<String>> {
        self.items(name)?
            .iter()
            .map(|item| match item {
                Value::Str(text) => Ok(text.clone()),
                other => Err(self.refuse(name, other)),
            })
            .collect()
    }

    fn models<T: FromInstance>(&self, name: &str) -> Result<Vec<T>> {
        self.items(name)?.iter().map(T::from_instance).collect()
    }
}

fn float(value: f64) -> Value {
    Value::Float(value)
}

fn optional_float(value: Option<f64>) -> Value {
    value.map_or(Value::None, Value::Float)
}

fn optional_bool(value: Option<bool>) -> Value {
    value.map_or(Value::None, Value::Bool)
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn strs(values: &[String]) -> Value {
    Value::Tuple(values.iter().map(|value| text(value)).collect())
}

/// The instances of `items` (a struct whose own instance cannot be built, which no class
/// of the module has, becomes `None`).
fn instances<T: FromInstance>(items: &[T]) -> Value {
    Value::Tuple(
        items
            .iter()
            .map(|item| item.to_instance().unwrap_or(Value::None))
            .collect(),
    )
}

// --------------------------------------------------------------------------------------
// An instance the port built
// --------------------------------------------------------------------------------------

/// An instance of the class of `T` that the port built as the reference builds it
/// (`Cls(**keywords)`), with its typed struct.
#[derive(Debug, Clone)]
pub struct Validated<T> {
    instance: Value,
    value: T,
}

impl<T: FromInstance> Validated<T> {
    /// `Cls(**keywords)`: validates the keywords with the class of `T`.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of keywords the class refuses.
    pub fn new(keywords: Vec<(&str, Value)>) -> Result<Self> {
        let data = Value::Dict(Dict::from_str_pairs(
            keywords
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect(),
        ));
        Self::validate(&data)
    }

    /// `Cls.model_validate(data)`.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of data the class refuses, and what a validator raises.
    pub fn validate(data: &Value) -> Result<Self> {
        let instance = model::model_validate(T::class(), data, None)?;
        let value = T::from_instance(&instance)?;
        Ok(Self { instance, value })
    }

    /// The instance as pydantic built it (`__dict__`, `model_fields_set`, `_uuid`).
    #[must_use]
    pub fn instance(&self) -> &Value {
        &self.instance
    }

    /// The typed struct.
    #[must_use]
    pub fn value(&self) -> &T {
        &self.value
    }

    /// The typed struct, the instance dropped.
    #[must_use]
    pub fn into_value(self) -> T {
        self.value
    }
}

impl<T> std::ops::Deref for Validated<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

// --------------------------------------------------------------------------------------
// Python operations of the validators
// --------------------------------------------------------------------------------------

/// `len(set(coordinates)) != len(coordinates)` for tuples of floats: whether two tuples are
/// equal item by item with Python's `==`. Every NaN is an object of its own here, so a
/// tuple with a NaN equals no other (the same NaN object twice would, by identity).
fn has_duplicate<const N: usize>(coordinates: &[[f64; N]]) -> bool {
    coordinates.iter().enumerate().any(|(index, a)| {
        coordinates[..index]
            .iter()
            .any(|b| a.iter().zip(b).all(|(x, y)| x == y))
    })
}

/// `x or 0.0` of an optional float: `None`, `0.0` and `-0.0` give `0.0`, NaN is true.
pub(crate) fn or_zero(value: Option<f64>) -> f64 {
    match value {
        Some(x) if x != 0.0 => x,
        _ => 0.0,
    }
}

// --------------------------------------------------------------------------------------
// The models
// --------------------------------------------------------------------------------------

/// `HeatPumpCOPPoint`: a COP sample at explicit outdoor and delivery rating temperatures.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpCopPoint {
    /// `outdoor_temperature_c` (the source temperature of a non-air heat pump).
    pub outdoor_temperature_c: f64,
    /// `delivery_temperature_c`.
    pub delivery_temperature_c: f64,
    /// `cop`.
    pub cop: f64,
}

impl FromInstance for HeatPumpCopPoint {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_cop_point()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            outdoor_temperature_c: f.float("outdoor_temperature_c")?,
            delivery_temperature_c: f.float("delivery_temperature_c")?,
            cop: f.float("cop")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("outdoor_temperature_c", float(self.outdoor_temperature_c)),
            ("delivery_temperature_c", float(self.delivery_temperature_c)),
            ("cop", float(self.cop)),
        ]
    }
}

/// `HeatPumpCapacityPoint`: a delivered-thermal power sample.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpCapacityPoint {
    /// `outdoor_temperature_c`.
    pub outdoor_temperature_c: f64,
    /// `delivery_temperature_c`.
    pub delivery_temperature_c: f64,
    /// `thermal_power_w`.
    pub thermal_power_w: f64,
}

impl FromInstance for HeatPumpCapacityPoint {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_capacity_point()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            outdoor_temperature_c: f.float("outdoor_temperature_c")?,
            delivery_temperature_c: f.float("delivery_temperature_c")?,
            thermal_power_w: f.float("thermal_power_w")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("outdoor_temperature_c", float(self.outdoor_temperature_c)),
            ("delivery_temperature_c", float(self.delivery_temperature_c)),
            ("thermal_power_w", float(self.thermal_power_w)),
        ]
    }
}

/// `HeatPumpOperatingPoint`: a paired heat/electric rating.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpOperatingPoint {
    /// `outdoor_temperature_c`.
    pub outdoor_temperature_c: f64,
    /// `delivery_temperature_c`.
    pub delivery_temperature_c: f64,
    /// `thermal_power_w`.
    pub thermal_power_w: f64,
    /// `electric_power_w`.
    pub electric_power_w: f64,
    /// `point_id`.
    pub point_id: String,
    /// `source`.
    pub source: String,
    /// `quality_flags`.
    pub quality_flags: Vec<String>,
}

impl HeatPumpOperatingPoint {
    /// `require_named_source`: the text of its `ValueError`, `None` where it passes.
    #[must_use]
    pub fn require_named_source(&self) -> Option<&'static str> {
        if pystr::strip(&self.point_id).is_empty() || pystr::strip(&self.source).is_empty() {
            return Some("Operating-point ID and source must not be blank");
        }
        None
    }
}

impl FromInstance for HeatPumpOperatingPoint {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_operating_point()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            outdoor_temperature_c: f.float("outdoor_temperature_c")?,
            delivery_temperature_c: f.float("delivery_temperature_c")?,
            thermal_power_w: f.float("thermal_power_w")?,
            electric_power_w: f.float("electric_power_w")?,
            point_id: f.str("point_id")?,
            source: f.str("source")?,
            quality_flags: f.strs("quality_flags")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("outdoor_temperature_c", float(self.outdoor_temperature_c)),
            ("delivery_temperature_c", float(self.delivery_temperature_c)),
            ("thermal_power_w", float(self.thermal_power_w)),
            ("electric_power_w", float(self.electric_power_w)),
            ("point_id", text(&self.point_id)),
            ("source", text(&self.source)),
            ("quality_flags", strs(&self.quality_flags)),
        ]
    }
}

/// `HeatPumpProvenance`: declared evidence and rating limitations.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpProvenance {
    /// `source`.
    pub source: String,
    /// `quality`: one of [`classes::PROVENANCE_QUALITIES`] when validated.
    pub quality: String,
    /// `source_sha256`.
    pub source_sha256: Option<String>,
    /// `electric_power_basis`: one of [`classes::ELECTRIC_POWER_BASES`] when validated.
    pub electric_power_basis: String,
    /// `assumptions`.
    pub assumptions: Vec<String>,
}

impl FromInstance for HeatPumpProvenance {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_provenance()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            source: f.str("source")?,
            quality: f.str("quality")?,
            source_sha256: f.optional_str("source_sha256")?,
            electric_power_basis: f.str("electric_power_basis")?,
            assumptions: f.strs("assumptions")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("source", text(&self.source)),
            ("quality", text(&self.quality)),
            (
                "source_sha256",
                self.source_sha256.as_deref().map_or(Value::None, text),
            ),
            ("electric_power_basis", text(&self.electric_power_basis)),
            ("assumptions", strs(&self.assumptions)),
        ]
    }
}

/// `HeatPumpProfile`: separate COP, maximum heat and optional minimum modulation maps.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpProfile {
    /// `profile_id`.
    pub profile_id: String,
    /// `heat_pump_type`: one of [`classes::HEAT_PUMP_TYPES`] when validated.
    pub heat_pump_type: String,
    /// `cop_points`.
    pub cop_points: Vec<HeatPumpCopPoint>,
    /// `thermal_max_points`.
    pub thermal_max_points: Vec<HeatPumpCapacityPoint>,
    /// `thermal_min_points`.
    pub thermal_min_points: Vec<HeatPumpCapacityPoint>,
    /// `cop_includes_defrost`.
    pub cop_includes_defrost: Option<bool>,
    /// `provenance`.
    pub provenance: HeatPumpProvenance,
    /// `operating_points`.
    pub operating_points: Vec<HeatPumpOperatingPoint>,
    /// `operating_point_interpolation`: `exact` or `linear_common_heat` when validated.
    pub operating_point_interpolation: String,
    /// `minimum_operating_outdoor_temperature_c`.
    pub minimum_operating_outdoor_temperature_c: Option<f64>,
    /// `maximum_operating_outdoor_temperature_c`.
    pub maximum_operating_outdoor_temperature_c: Option<f64>,
}

impl HeatPumpProfile {
    /// `validate_maps`: the text of its `ValueError`, `None` where it passes.
    ///
    /// The checks in the order of the source. Coordinates compare with Python's `==` (zeros
    /// of both signs are one coordinate, a NaN is none other); the electric powers of an
    /// operating slice are compared after `sorted(slice, key=thermal_power_w)`, Python's
    /// stable sort with `<`.
    #[must_use]
    pub fn validate_maps(&self) -> Option<&'static str> {
        if pystr::strip(&self.profile_id).is_empty()
            || pystr::strip(&self.provenance.source).is_empty()
        {
            return Some("Profile identifiers and sources must not be blank");
        }
        if self.cop_points.is_empty() && self.operating_points.is_empty() {
            return Some("Heat pump profile requires cop_points or operating_points");
        }
        let cop: Vec<[f64; 2]> = self
            .cop_points
            .iter()
            .map(|p| [p.delivery_temperature_c, p.outdoor_temperature_c])
            .collect();
        let capacity = |points: &[HeatPumpCapacityPoint]| -> Vec<[f64; 2]> {
            points
                .iter()
                .map(|p| [p.delivery_temperature_c, p.outdoor_temperature_c])
                .collect()
        };
        for coordinates in [
            cop,
            capacity(&self.thermal_min_points),
            capacity(&self.thermal_max_points),
        ] {
            if has_duplicate(&coordinates) {
                return Some("Performance maps must not contain duplicate coordinates");
            }
        }
        // `maxima.get(...)`: the value of the last maximum at the coordinates.
        for point in &self.thermal_min_points {
            let maximum = self
                .thermal_max_points
                .iter()
                .rev()
                .find(|p| {
                    p.delivery_temperature_c == point.delivery_temperature_c
                        && p.outdoor_temperature_c == point.outdoor_temperature_c
                })
                .map(|p| p.thermal_power_w);
            if let Some(maximum) = maximum
                && point.thermal_power_w > maximum
            {
                return Some("Minimum thermal power must not exceed maximum thermal power");
            }
        }
        let operating: Vec<[f64; 3]> = self
            .operating_points
            .iter()
            .map(|p| {
                [
                    p.delivery_temperature_c,
                    p.outdoor_temperature_c,
                    p.thermal_power_w,
                ]
            })
            .collect();
        if has_duplicate(&operating) {
            return Some("Operating maps must not contain duplicate heat-load coordinates");
        }
        for slice in operating_slices(&self.operating_points) {
            let mut ordered = slice;
            sort_by_float(&mut ordered, |p| p.thermal_power_w);
            if ordered
                .windows(2)
                .any(|pair| pair[0].electric_power_w > pair[1].electric_power_w)
            {
                return Some("Electrical power must be nondecreasing along an operating slice");
            }
        }
        if let (Some(minimum), Some(maximum)) = (
            self.minimum_operating_outdoor_temperature_c,
            self.maximum_operating_outdoor_temperature_c,
        ) && minimum > maximum
        {
            return Some("Minimum operating outdoor temperature must not exceed maximum");
        }
        None
    }
}

/// The slices of `validate_maps`: the points grouped by `(delivery, outdoor)` in the order
/// the dict first sees each key.
fn operating_slices(points: &[HeatPumpOperatingPoint]) -> Vec<Vec<&HeatPumpOperatingPoint>> {
    let mut keys: Vec<[f64; 2]> = Vec::new();
    let mut slices: Vec<Vec<&HeatPumpOperatingPoint>> = Vec::new();
    for point in points {
        let key = [point.delivery_temperature_c, point.outdoor_temperature_c];
        match keys.iter().position(|k| k[0] == key[0] && k[1] == key[1]) {
            Some(index) => slices[index].push(point),
            None => {
                keys.push(key);
                slices.push(vec![point]);
            }
        }
    }
    slices
}

/// `items.sort(key=key)` of float keys: Python's stable merge sort with `<`, NaN included.
pub(crate) fn sort_by_float<T>(items: &mut Vec<T>, key: impl Fn(&T) -> f64) {
    let mut keyed: Vec<(f64, usize)> = items.iter().enumerate().map(|(i, t)| (key(t), i)).collect();
    // A comparison of floats never raises.
    let _ = pysort::sort(&mut keyed, |a, b| Ok(a.0 < b.0));
    let mut slots: Vec<Option<T>> = items.drain(..).map(Some).collect();
    items.extend(
        keyed
            .into_iter()
            .filter_map(|(_, index)| slots[index].take()),
    );
}

impl FromInstance for HeatPumpProfile {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_profile()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            profile_id: f.str("profile_id")?,
            heat_pump_type: f.str("heat_pump_type")?,
            cop_points: f.models("cop_points")?,
            thermal_max_points: f.models("thermal_max_points")?,
            thermal_min_points: f.models("thermal_min_points")?,
            cop_includes_defrost: f.optional_bool("cop_includes_defrost")?,
            provenance: HeatPumpProvenance::from_instance(f.get("provenance")?)?,
            operating_points: f.models("operating_points")?,
            operating_point_interpolation: f.str("operating_point_interpolation")?,
            minimum_operating_outdoor_temperature_c: f
                .optional_float("minimum_operating_outdoor_temperature_c")?,
            maximum_operating_outdoor_temperature_c: f
                .optional_float("maximum_operating_outdoor_temperature_c")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("profile_id", text(&self.profile_id)),
            ("heat_pump_type", text(&self.heat_pump_type)),
            ("cop_points", instances(&self.cop_points)),
            ("thermal_max_points", instances(&self.thermal_max_points)),
            ("thermal_min_points", instances(&self.thermal_min_points)),
            (
                "cop_includes_defrost",
                optional_bool(self.cop_includes_defrost),
            ),
            (
                "provenance",
                self.provenance.to_instance().unwrap_or(Value::None),
            ),
            ("operating_points", instances(&self.operating_points)),
            (
                "operating_point_interpolation",
                text(&self.operating_point_interpolation),
            ),
            (
                "minimum_operating_outdoor_temperature_c",
                optional_float(self.minimum_operating_outdoor_temperature_c),
            ),
            (
                "maximum_operating_outdoor_temperature_c",
                optional_float(self.maximum_operating_outdoor_temperature_c),
            ),
        ]
    }
}

/// `HeatPumpDefrostSettings`: opt-in defrost correction.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpDefrostSettings {
    /// `mode`: one of [`classes::DEFROST_MODES`] when validated.
    pub mode: String,
    /// `allow_unknown_cop_basis`.
    pub allow_unknown_cop_basis: bool,
    /// `frost_rate_per_run_hour`.
    pub frost_rate_per_run_hour: f64,
    /// `frost_zone_full_below_c`.
    pub frost_zone_full_below_c: f64,
    /// `frost_zone_end_c`.
    pub frost_zone_end_c: f64,
    /// `frost_humidity_gate_start_percent`.
    pub frost_humidity_gate_start_percent: f64,
    /// `frost_humidity_gate_full_percent`.
    pub frost_humidity_gate_full_percent: f64,
    /// `frost_energy_per_defrost_kwh`.
    pub frost_energy_per_defrost_kwh: Option<f64>,
}

impl Default for HeatPumpDefrostSettings {
    /// `HeatPumpDefrostSettings()`.
    fn default() -> Self {
        Self {
            mode: "off".to_owned(),
            allow_unknown_cop_basis: false,
            frost_rate_per_run_hour: 0.58,
            frost_zone_full_below_c: 1.0,
            frost_zone_end_c: 5.0,
            frost_humidity_gate_start_percent: 80.0,
            frost_humidity_gate_full_percent: 100.0,
            frost_energy_per_defrost_kwh: None,
        }
    }
}

impl HeatPumpDefrostSettings {
    /// `validate_frost_ramps`: the text of its `ValueError`, `None` where it passes.
    #[must_use]
    pub fn validate_frost_ramps(&self) -> Option<&'static str> {
        if self.frost_zone_end_c <= self.frost_zone_full_below_c {
            return Some("frost_zone_end_c must exceed frost_zone_full_below_c");
        }
        if self.frost_humidity_gate_full_percent <= self.frost_humidity_gate_start_percent {
            return Some(
                "frost_humidity_gate_full_percent must exceed frost_humidity_gate_start_percent",
            );
        }
        None
    }
}

impl FromInstance for HeatPumpDefrostSettings {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_defrost_settings()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            mode: f.str("mode")?,
            allow_unknown_cop_basis: f.bool("allow_unknown_cop_basis")?,
            frost_rate_per_run_hour: f.float("frost_rate_per_run_hour")?,
            frost_zone_full_below_c: f.float("frost_zone_full_below_c")?,
            frost_zone_end_c: f.float("frost_zone_end_c")?,
            frost_humidity_gate_start_percent: f.float("frost_humidity_gate_start_percent")?,
            frost_humidity_gate_full_percent: f.float("frost_humidity_gate_full_percent")?,
            frost_energy_per_defrost_kwh: f.optional_float("frost_energy_per_defrost_kwh")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("mode", text(&self.mode)),
            (
                "allow_unknown_cop_basis",
                Value::Bool(self.allow_unknown_cop_basis),
            ),
            (
                "frost_rate_per_run_hour",
                float(self.frost_rate_per_run_hour),
            ),
            (
                "frost_zone_full_below_c",
                float(self.frost_zone_full_below_c),
            ),
            ("frost_zone_end_c", float(self.frost_zone_end_c)),
            (
                "frost_humidity_gate_start_percent",
                float(self.frost_humidity_gate_start_percent),
            ),
            (
                "frost_humidity_gate_full_percent",
                float(self.frost_humidity_gate_full_percent),
            ),
            (
                "frost_energy_per_defrost_kwh",
                optional_float(self.frost_energy_per_defrost_kwh),
            ),
        ]
    }
}

/// `HeatPumpPerformance`: an evaluated rating.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpPerformance {
    /// `cop`.
    pub cop: f64,
    /// `min_electric_power_w`.
    pub min_electric_power_w: Option<f64>,
    /// `max_electric_power_w`.
    pub max_electric_power_w: f64,
    /// `min_thermal_power_w`.
    pub min_thermal_power_w: Option<f64>,
    /// `max_thermal_power_w`.
    pub max_thermal_power_w: f64,
    /// `supported`.
    pub supported: bool,
    /// `quality_flags`.
    pub quality_flags: Vec<String>,
    /// `dew_point_c`.
    pub dew_point_c: Option<f64>,
    /// `estimated_evaporator_temperature_c`.
    pub estimated_evaporator_temperature_c: Option<f64>,
    /// `defrost_multiplier`.
    pub defrost_multiplier: f64,
    /// `defrost_rate_per_hour`.
    pub defrost_rate_per_hour: Option<f64>,
}

impl FromInstance for HeatPumpPerformance {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_performance()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            cop: f.float("cop")?,
            min_electric_power_w: f.optional_float("min_electric_power_w")?,
            max_electric_power_w: f.float("max_electric_power_w")?,
            min_thermal_power_w: f.optional_float("min_thermal_power_w")?,
            max_thermal_power_w: f.float("max_thermal_power_w")?,
            supported: f.bool("supported")?,
            quality_flags: f.strs("quality_flags")?,
            dew_point_c: f.optional_float("dew_point_c")?,
            estimated_evaporator_temperature_c: f
                .optional_float("estimated_evaporator_temperature_c")?,
            defrost_multiplier: f.float("defrost_multiplier")?,
            defrost_rate_per_hour: f.optional_float("defrost_rate_per_hour")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("cop", float(self.cop)),
            (
                "min_electric_power_w",
                optional_float(self.min_electric_power_w),
            ),
            ("max_electric_power_w", float(self.max_electric_power_w)),
            (
                "min_thermal_power_w",
                optional_float(self.min_thermal_power_w),
            ),
            ("max_thermal_power_w", float(self.max_thermal_power_w)),
            ("supported", Value::Bool(self.supported)),
            ("quality_flags", strs(&self.quality_flags)),
            ("dew_point_c", optional_float(self.dew_point_c)),
            (
                "estimated_evaporator_temperature_c",
                optional_float(self.estimated_evaporator_temperature_c),
            ),
            ("defrost_multiplier", float(self.defrost_multiplier)),
            (
                "defrost_rate_per_hour",
                optional_float(self.defrost_rate_per_hour),
            ),
        ]
    }
}

/// `HeatPumpElectricalSettings`: optional electrical consumption outside the COP boundary.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeatPumpElectricalSettings {
    /// `standby_power_w`.
    pub standby_power_w: Option<f64>,
    /// `running_auxiliary_power_w`.
    pub running_auxiliary_power_w: Option<f64>,
    /// `startup_energy_wh`.
    pub startup_energy_wh: Option<f64>,
    /// `startup_warmup_seconds`.
    pub startup_warmup_seconds: Option<f64>,
    /// `extras_are_outside_cop`.
    pub extras_are_outside_cop: bool,
}

impl HeatPumpElectricalSettings {
    /// `require_explicit_electrical_boundary`: the text of its `ValueError`, `None` where it
    /// passes.
    #[must_use]
    pub fn require_explicit_electrical_boundary(&self) -> Option<&'static str> {
        if !self.extras_are_outside_cop
            && [
                self.standby_power_w,
                self.running_auxiliary_power_w,
                self.startup_energy_wh,
                self.startup_warmup_seconds,
            ]
            .iter()
            .any(|value| value.is_some_and(|v| v > 0.0))
        {
            return Some("Additional electricity must be explicitly outside the COP boundary");
        }
        None
    }

    /// `startup_modelled`: `(startup_energy_wh or 0.0) > 0 or (startup_warmup_seconds or
    /// 0.0) > 0`.
    #[must_use]
    pub fn startup_modelled(&self) -> bool {
        or_zero(self.startup_energy_wh) > 0.0 || or_zero(self.startup_warmup_seconds) > 0.0
    }
}

impl FromInstance for HeatPumpElectricalSettings {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_electrical_settings()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            standby_power_w: f.optional_float("standby_power_w")?,
            running_auxiliary_power_w: f.optional_float("running_auxiliary_power_w")?,
            startup_energy_wh: f.optional_float("startup_energy_wh")?,
            startup_warmup_seconds: f.optional_float("startup_warmup_seconds")?,
            extras_are_outside_cop: f.bool("extras_are_outside_cop")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("standby_power_w", optional_float(self.standby_power_w)),
            (
                "running_auxiliary_power_w",
                optional_float(self.running_auxiliary_power_w),
            ),
            ("startup_energy_wh", optional_float(self.startup_energy_wh)),
            (
                "startup_warmup_seconds",
                optional_float(self.startup_warmup_seconds),
            ),
            (
                "extras_are_outside_cop",
                Value::Bool(self.extras_are_outside_cop),
            ),
        ]
    }
}

/// `HeatPumpElectricalBreakdown`: interval electricity with auditable components.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpElectricalBreakdown {
    /// `base_energy_wh`.
    pub base_energy_wh: f64,
    /// `standby_energy_wh`.
    pub standby_energy_wh: f64,
    /// `auxiliary_energy_wh`.
    pub auxiliary_energy_wh: f64,
    /// `startup_energy_wh`.
    pub startup_energy_wh: f64,
    /// `total_energy_wh`.
    pub total_energy_wh: f64,
    /// `mean_electric_power_w`.
    pub mean_electric_power_w: f64,
    /// `started`.
    pub started: bool,
    /// `quality_flags`.
    pub quality_flags: Vec<String>,
}

impl FromInstance for HeatPumpElectricalBreakdown {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_electrical_breakdown()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            base_energy_wh: f.float("base_energy_wh")?,
            standby_energy_wh: f.float("standby_energy_wh")?,
            auxiliary_energy_wh: f.float("auxiliary_energy_wh")?,
            startup_energy_wh: f.float("startup_energy_wh")?,
            total_energy_wh: f.float("total_energy_wh")?,
            mean_electric_power_w: f.float("mean_electric_power_w")?,
            started: f.bool("started")?,
            quality_flags: f.strs("quality_flags")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("base_energy_wh", float(self.base_energy_wh)),
            ("standby_energy_wh", float(self.standby_energy_wh)),
            ("auxiliary_energy_wh", float(self.auxiliary_energy_wh)),
            ("startup_energy_wh", float(self.startup_energy_wh)),
            ("total_energy_wh", float(self.total_energy_wh)),
            ("mean_electric_power_w", float(self.mean_electric_power_w)),
            ("started", Value::Bool(self.started)),
            ("quality_flags", strs(&self.quality_flags)),
        ]
    }
}

/// `HeatPumpThermalEstimate`: heat inferred from an electrical snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct HeatPumpThermalEstimate {
    /// `thermal_power_w`.
    pub thermal_power_w: f64,
    /// `estimated` (`Literal[True]`).
    pub estimated: bool,
    /// `quality_flags`.
    pub quality_flags: Vec<String>,
}

impl FromInstance for HeatPumpThermalEstimate {
    fn class() -> &'static Arc<ModelClass> {
        classes::heat_pump_thermal_estimate()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            thermal_power_w: f.float("thermal_power_w")?,
            estimated: f.bool("estimated")?,
            quality_flags: f.strs("quality_flags")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("thermal_power_w", float(self.thermal_power_w)),
            ("estimated", Value::Bool(self.estimated)),
            ("quality_flags", strs(&self.quality_flags)),
        ]
    }
}

/// `WaterHeatingCurve`: an explicit linear water-flow curve.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterHeatingCurve {
    /// `design_outdoor_temperature_c`.
    pub design_outdoor_temperature_c: f64,
    /// `heating_limit_outdoor_temperature_c`.
    pub heating_limit_outdoor_temperature_c: f64,
    /// `min_flow_temperature_c`.
    pub min_flow_temperature_c: f64,
    /// `max_flow_temperature_c`.
    pub max_flow_temperature_c: f64,
    /// `reference_room_temperature_c`.
    pub reference_room_temperature_c: f64,
    /// `room_target_correction_gain`.
    pub room_target_correction_gain: f64,
}

impl WaterHeatingCurve {
    /// `require_ordered_curve`: the text of its `ValueError`, `None` where it passes.
    #[must_use]
    pub fn require_ordered_curve(&self) -> Option<&'static str> {
        if self.design_outdoor_temperature_c >= self.heating_limit_outdoor_temperature_c {
            return Some("Design outdoor temperature must be below the heating limit");
        }
        if self.min_flow_temperature_c > self.max_flow_temperature_c {
            return Some("Minimum flow temperature must not exceed maximum");
        }
        None
    }
}

impl FromInstance for WaterHeatingCurve {
    fn class() -> &'static Arc<ModelClass> {
        classes::water_heating_curve()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            design_outdoor_temperature_c: f.float("design_outdoor_temperature_c")?,
            heating_limit_outdoor_temperature_c: f.float("heating_limit_outdoor_temperature_c")?,
            min_flow_temperature_c: f.float("min_flow_temperature_c")?,
            max_flow_temperature_c: f.float("max_flow_temperature_c")?,
            reference_room_temperature_c: f.float("reference_room_temperature_c")?,
            room_target_correction_gain: f.float("room_target_correction_gain")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            (
                "design_outdoor_temperature_c",
                float(self.design_outdoor_temperature_c),
            ),
            (
                "heating_limit_outdoor_temperature_c",
                float(self.heating_limit_outdoor_temperature_c),
            ),
            ("min_flow_temperature_c", float(self.min_flow_temperature_c)),
            ("max_flow_temperature_c", float(self.max_flow_temperature_c)),
            (
                "reference_room_temperature_c",
                float(self.reference_room_temperature_c),
            ),
            (
                "room_target_correction_gain",
                float(self.room_target_correction_gain),
            ),
        ]
    }
}

/// `WaterHeatingCurveResult`: a bounded delivery rating and the heating-limit request.
#[derive(Debug, Clone, PartialEq)]
pub struct WaterHeatingCurveResult {
    /// `flow_temperature_c`.
    pub flow_temperature_c: f64,
    /// `unbounded_flow_temperature_c`.
    pub unbounded_flow_temperature_c: f64,
    /// `heating_requested`.
    pub heating_requested: bool,
    /// `quality_flags`.
    pub quality_flags: Vec<String>,
}

impl FromInstance for WaterHeatingCurveResult {
    fn class() -> &'static Arc<ModelClass> {
        classes::water_heating_curve_result()
    }

    fn from_instance(value: &Value) -> Result<Self> {
        let f = Fields::of(value, Self::class())?;
        Ok(Self {
            flow_temperature_c: f.float("flow_temperature_c")?,
            unbounded_flow_temperature_c: f.float("unbounded_flow_temperature_c")?,
            heating_requested: f.bool("heating_requested")?,
            quality_flags: f.strs("quality_flags")?,
        })
    }

    fn fields(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("flow_temperature_c", float(self.flow_temperature_c)),
            (
                "unbounded_flow_temperature_c",
                float(self.unbounded_flow_temperature_c),
            ),
            ("heating_requested", Value::Bool(self.heating_requested)),
            ("quality_flags", strs(&self.quality_flags)),
        ]
    }
}
