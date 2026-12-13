//! Replay the measured households of parity/targets/presencehistory.py.
#[path = "support/close.rs"]
mod close;
mod common;
mod support;

use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;
use eos_thermal::presencehistory::{
    Correction, ForecastOptions, PresenceForecastSettings, forecast_presence,
};
use eos_thermal::quality::{MeasurementSample, SampleQuality, SampleStatus};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tz;
use eos_time::tzdb::TzSource;
use support::{datetime, plain, setup};

fn samples(segments: &Golden, key: &str, zone: &str) -> Result<Vec<MeasurementSample>, Error> {
    let mut samples = Vec::new();
    let tz = tz::timezone(zone).map_err(setup)?;
    for segment in segments.as_list()? {
        let [start, step, count, value, status] = segment.as_list()? else {
            return Err(setup("bad segment"));
        };
        let status = match status.as_str()? {
            "measured" => SampleStatus::Measured,
            "estimated" => SampleStatus::Estimated,
            "invalid" => SampleStatus::Invalid,
            "unavailable" => SampleStatus::Unavailable,
            other => return Err(setup(other)),
        };
        for i in 0..count.as_i64()? {
            let at = start.as_i64()? + i * step.as_i64()?;
            samples.push(MeasurementSample {
                date_time: support::datetime_at(at * 1_000_000, &tz)?,
                key: key.to_owned(),
                value: value.as_optional_f64()?,
                quality: SampleQuality {
                    status,
                    ..Default::default()
                },
            });
        }
    }
    Ok(samples)
}

fn estimates(values: Vec<Value>) -> Golden {
    Golden::list(values.iter().map(|model| {
        let Value::Model(instance) = model else {
            panic!("expected a PresenceEstimate")
        };
        Golden::map(
            instance
                .dict
                .iter()
                .map(|(key, v)| (key.clone(), common::encode(v))),
        )
    }))
}

fn forecast(call: &Call) -> Result<eos_thermal::Result<Golden>, Error> {
    let segments = call.arg("segments")?;
    let samples = samples(
        segments,
        call.arg("sample_key")?.as_str()?,
        call.arg("sample_zone")?.as_str()?,
    )?;
    let now = datetime(call.arg("now")?)?;
    let starts = call
        .arg("starts")?
        .as_list()?
        .iter()
        .map(datetime)
        .collect::<Result<Vec<_>, _>>()?;
    let zone = call.arg("timezone_name")?.as_str()?;
    let key = call.arg("measurement_key")?.as_str()?;
    let first = match call.arg("first_interval_end")? {
        Golden::Null => None,
        t => Some(datetime(t)?),
    };
    let windows = call
        .arg("ignore_windows")?
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list()?;
            Ok((pair[0].as_str()?.to_owned(), pair[1].as_str()?.to_owned()))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let raw = plain(call.arg("settings")?)?;
    let correction = plain(call.arg("correction")?)?;
    let absences = plain(call.arg("absences")?)?;
    Ok((|| {
        let settings = PresenceForecastSettings::from_value(&raw)?;
        let correction = match correction {
            Value::None => None,
            _ => Some(Correction::validate(&correction)?),
        };
        let absences = match absences {
            Value::List(rows) => Some(
                rows.iter()
                    .map(eos_thermal::presencehistory::validate_absence)
                    .collect::<eos_thermal::Result<Vec<_>>>()?,
            ),
            _ => None,
        };
        let options = ForecastOptions {
            correction: correction.as_ref(),
            absences: absences.as_deref(),
            ignore_windows: &windows,
            first_interval_end: first.as_ref(),
        };
        forecast_presence(&samples, key, &now, &starts, zone, &settings, &options).map(estimates)
    })())
}

#[test]
fn households() -> Result<(), Error> {
    let mut report = Report::new();
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
    for call in &Case::load("presencehistory/forecast")?.calls {
        let actual = with_context(context.clone(), || forecast(call))?;
        report.add(call.compare_outcome(actual.map(|v| close::within_bar(call.result(), v))));
    }
    report.finish();
    Ok(())
}
