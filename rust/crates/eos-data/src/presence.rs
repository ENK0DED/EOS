//! Ordered measurement history for both consumers of `prediction/presence.py`.
//! The normal vector-returning measurement API retains its sample limits.

use std::cell::RefCell;

use eos_pydantic::model::model_validate;
use eos_pydantic::value::{Dict, Value};
use eos_thermal::presencehistory::{HistorySource, SampleVisitor};
use eos_time::datetime::DateTime;

use crate::measurement::{Measurement, window};
use crate::quality::{MeasurementSample, measurement_sample, qualities, quality, sample_error};
use crate::record::DataRecord;
use crate::timestamp::instant_us;
use crate::{DataError, Result};

/// The live, ordered reader. Preserve the caller's error conversion at the
/// thermal boundary, including process failures that must abort a run.
pub struct PresenceReader<'a, 'store> {
    /// Measurement store shared with other providers or devices in this run.
    pub store: &'a RefCell<&'store mut Measurement>,
    /// Convert a measurement failure for the calling service.
    pub error: &'a dyn Fn(DataError) -> eos_thermal::Error,
}

// Imported samples already have a validated quality and an aware date. Avoid
// constructing a second model for each binary reading. Other raw imports go
// through the same strict value validation as Measurement.get_samples.
fn sample(
    record: &DataRecord,
    key: &str,
    date: &DateTime,
    value: &Value,
) -> Result<MeasurementSample> {
    let value = match value {
        Value::Float(x) if x.is_finite() => Some(*x),
        Value::None => None,
        _ => {
            let mut fields = Dict::from_str_pairs(vec![
                ("key".into(), Value::from(key)),
                (
                    "date_time".into(),
                    eos_pydantic_time::objects::from_datetime(date.clone()),
                ),
                ("value".into(), value.clone()),
            ]);
            if let Some(q) = qualities(record).and_then(|d| d.get_str(key)) {
                fields.insert(Value::from("quality"), q.clone());
            }
            let model = model_validate(measurement_sample(), &Value::Dict(fields), None)
                .map_err(DataError::from_model)?;
            return MeasurementSample::from_instance(&model).map_err(sample_error);
        }
    };
    Ok(MeasurementSample {
        date_time: date.clone(),
        key: key.to_owned(),
        value,
        quality: quality(record, key)?,
    })
}

impl HistorySource for PresenceReader<'_, '_> {
    fn batch_size(&self) -> usize {
        32
    }

    fn visit(
        &self,
        keys: &[&str],
        from: &DateTime,
        until: &DateTime,
        visit: &mut SampleVisitor<'_>,
    ) -> eos_thermal::Result<()> {
        if from.tz.is_none() || until.tz.is_none() {
            return Err((self.error)(DataError::value(
                "Explicit timezone required.",
            )));
        }
        let mut store = self.store.borrow_mut();
        let lo = instant_us(from).map_err(self.error)?;
        let hi = instant_us(until).map_err(self.error)?;
        if hi <= lo || hi - lo > 90 * 86_400_000_000 {
            return Err((self.error)(DataError::value(
                "Require a positive range of at most 90 days.",
            )));
        }
        let mut active = keys.len();
        for (i, key) in keys.iter().enumerate() {
            let channel = if key.len() > 1024 {
                Err(DataError::not_supported(
                    "Presence history exceeds supported bounds",
                ))
            } else {
                store.measurement_channel(key)
            };
            if let Err(error) = channel {
                visit(i, Err((self.error)(error)));
                active = i;
                break;
            }
        }
        if active == 0 {
            return Ok(());
        }
        window(&mut store.sequence, lo, hi, |record| {
            let Some(date) = record.date_time() else {
                return Ok(());
            };
            for (i, key) in keys[..active].iter().enumerate() {
                let Some(value) = record.configured_value(key) else {
                    continue;
                };
                match sample(record, key, date, value) {
                    Ok(reading) => visit(i, Ok(&reading)),
                    Err(error) if i == 0 => return Err(error),
                    Err(error) => {
                        visit(i, Err((self.error)(error)));
                        active = i;
                        break;
                    }
                }
            }
            Ok(())
        })
        .map_err(self.error)
    }
}
