//! `measurement/quality.py`: optional quality information on raw measurement samples.
//!
//! The module belongs to the measurement package, which has no crate yet; it moves there
//! when that crate exists (`rust/PORTING.md`, section of `eos-thermal`).

use std::sync::{Arc, OnceLock};

use eos_pydantic::model::{Error as ModelError, model_validate};
use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, PyErrorValue, Value};
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::from_datetime;
use eos_time::datetime::DateTime;

use crate::error::{Error, Result};
use crate::fields::{datetime_of, get, optional_float_of, optional_str_of, str_of};

/// `SampleQuality`: reset marks the first reading after a reset; generation identifies a
/// meter.
pub fn sample_quality() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("SampleQuality")
            .config(Config {
                extra: Extra::Forbid,
                ..Config::default()
            })
            .field(
                "status",
                Type::Literal(
                    ["measured", "estimated", "invalid", "unavailable"]
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                ),
                Field::default("measured"),
            )
            .field("reset", Type::Bool, Field::default(false))
            .field(
                "generation",
                Type::optional(Type::Str),
                Field::default(Value::None).max_length(128),
            )
            .build()
    })
}

/// `SampleQuality()`: the default of `MeasurementSample.quality`, with the exception the
/// call raises (a `ValidationError` as its class and text).
fn default_quality() -> std::result::Result<Value, PyErrorValue> {
    model_validate(sample_quality(), &Value::Dict(Dict::new()), None).map_err(|error| match error {
        ModelError::Raised(raised) => raised,
        ModelError::Validation(error) => PyErrorValue {
            class: "ValidationError".to_owned(),
            message: error.to_string(),
        },
    })
}

/// `MeasurementSample`: the complete replacement of one key and timestamp.
pub fn measurement_sample() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("MeasurementSample")
            .config(Config {
                extra: Extra::Forbid,
                allow_inf_nan: false,
                ..Config::default()
            })
            .field("date_time", pt::aware_datetime(), Field::required())
            .field("key", Type::Str, Field::required())
            .field(
                "value",
                Type::optional(Type::Float),
                Field::required().strict(true),
            )
            .field(
                "quality",
                Type::Model(Arc::clone(sample_quality())),
                Field::try_factory("SampleQuality", default_quality),
            )
            .build()
    })
}

/// `SampleQuality.status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleStatus {
    /// `"measured"`.
    Measured,
    /// `"estimated"`.
    Estimated,
    /// `"invalid"`.
    Invalid,
    /// `"unavailable"`.
    Unavailable,
}

/// The fields of a `SampleQuality`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleQuality {
    /// `status`.
    pub status: SampleStatus,
    /// `reset`.
    pub reset: bool,
    /// `generation`.
    pub generation: Option<String>,
}

impl Default for SampleQuality {
    fn default() -> Self {
        Self {
            status: SampleStatus::Measured,
            reset: false,
            generation: None,
        }
    }
}

/// The fields of a `MeasurementSample`.
#[derive(Debug, Clone)]
pub struct MeasurementSample {
    /// `date_time`: an aware date-time.
    pub date_time: DateTime,
    /// `key`.
    pub key: String,
    /// `value`.
    pub value: Option<f64>,
    /// `quality`.
    pub quality: SampleQuality,
}

impl MeasurementSample {
    /// The sample of a validated `MeasurementSample` instance.
    ///
    /// # Errors
    ///
    /// `TypeError` for a value that is no validated instance.
    pub fn from_instance(instance: &Value) -> Result<Self> {
        const CLASS: &str = "MeasurementSample";
        let quality = get(instance, "quality").ok_or_else(|| {
            Error::Type("MeasurementSample.quality is not a validated field".into())
        })?;
        let status = match str_of(quality, "SampleQuality", "status")?.as_str() {
            "measured" => SampleStatus::Measured,
            "estimated" => SampleStatus::Estimated,
            "invalid" => SampleStatus::Invalid,
            "unavailable" => SampleStatus::Unavailable,
            _ => {
                return Err(Error::Type(
                    "SampleQuality.status is not a validated field".into(),
                ));
            }
        };
        let reset = match get(quality, "reset") {
            Some(Value::Bool(flag)) => *flag,
            _ => {
                return Err(Error::Type(
                    "SampleQuality.reset is not a validated field".into(),
                ));
            }
        };
        Ok(Self {
            date_time: datetime_of(instance, CLASS, "date_time")?,
            key: str_of(instance, CLASS, "key")?,
            value: optional_float_of(instance, CLASS, "value")?,
            quality: SampleQuality {
                status,
                reset,
                generation: optional_str_of(quality, "SampleQuality", "generation")?,
            },
        })
    }

    /// The validated `MeasurementSample` instance of the sample:
    /// `MeasurementSample(date_time=..., key=..., value=..., quality=SampleQuality(...))`,
    /// the quality given its status, and its reset and generation where they differ from
    /// the defaults (the fields the instance records as set).
    ///
    /// # Errors
    ///
    /// The `ValidationError` of a sample the model refuses, such as a non-finite value.
    pub fn to_instance(&self) -> Result<Value> {
        let status = match self.quality.status {
            SampleStatus::Measured => "measured",
            SampleStatus::Estimated => "estimated",
            SampleStatus::Invalid => "invalid",
            SampleStatus::Unavailable => "unavailable",
        };
        let mut quality = Dict::new();
        quality.insert(Value::from("status"), Value::from(status));
        if self.quality.reset {
            quality.insert(Value::from("reset"), Value::Bool(true));
        }
        if let Some(generation) = &self.quality.generation {
            quality.insert(Value::from("generation"), Value::from(generation.as_str()));
        }
        let quality = model_validate(sample_quality(), &Value::Dict(quality), None)
            .map_err(Error::from_model)?;
        let mut sample = Dict::new();
        sample.insert(
            Value::from("date_time"),
            from_datetime(self.date_time.clone()),
        );
        sample.insert(Value::from("key"), Value::from(self.key.as_str()));
        sample.insert(
            Value::from("value"),
            self.value.map_or(Value::None, Value::Float),
        );
        sample.insert(Value::from("quality"), quality);
        model_validate(measurement_sample(), &Value::Dict(sample), None).map_err(Error::from_model)
    }

    /// `sample.date_time.timestamp()`.
    pub(crate) fn timestamp(&self) -> Result<f64> {
        Ok(self.date_time.timestamp()?)
    }

    /// `sample.quality.status != "measured" or sample.value is None or not
    /// math.isfinite(sample.value)`: whether the sample holds no real measured value.
    pub(crate) fn measured_value(&self) -> Option<f64> {
        match self.value {
            Some(value) if self.quality.status == SampleStatus::Measured && value.is_finite() => {
                Some(value)
            }
            _ => None,
        }
    }
}
