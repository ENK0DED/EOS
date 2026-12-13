//! measurement/quality.py shares its validated types with thermal and energy.
pub use eos_thermal::quality::{
    MeasurementSample, SampleQuality, SampleStatus, measurement_sample, sample_quality,
};

use crate::{DataError, Result, record::DataRecord};
use eos_pydantic::value::{Dict, Value};

pub(crate) fn sample_error(e: eos_thermal::Error) -> DataError {
    match e {
        eos_thermal::Error::Value(s) => DataError::value(s),
        eos_thermal::Error::Type(s) => DataError::type_error(s),
        eos_thermal::Error::Other { class, message } => DataError::new(class, message),
        eos_thermal::Error::Validation(v) => DataError::validation(&v),
    }
}

pub(crate) fn qualities(record: &DataRecord) -> Option<&Dict> {
    match record.model()?.get("sample_quality")? {
        Value::Dict(d) => Some(d),
        _ => None,
    }
}

pub(crate) fn quality(record: &DataRecord, key: &str) -> Result<SampleQuality> {
    let Some(Value::Model(q)) = qualities(record).and_then(|d| d.get_str(key)) else {
        return Ok(SampleQuality::default());
    };
    let status = match q.get("status").and_then(Value::as_str_like) {
        Some("measured") => SampleStatus::Measured,
        Some("estimated") => SampleStatus::Estimated,
        Some("invalid") => SampleStatus::Invalid,
        Some("unavailable") => SampleStatus::Unavailable,
        _ => return Err(DataError::type_error("Invalid sample quality")),
    };
    Ok(SampleQuality {
        status,
        reset: matches!(q.get("reset"), Some(Value::Bool(true))),
        generation: q
            .get("generation")
            .and_then(Value::as_str_like)
            .map(str::to_owned),
    })
}
