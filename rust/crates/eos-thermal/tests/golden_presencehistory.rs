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

use eos_core::pathlib::{Fs, PyPath};
use eos_pydantic_time::objects::from_datetime;
use eos_thermal::presencehistory::{
    PROVIDER_ID, PresenceHistory, PresenceHistoryInputs, PresenceRecord, PresenceSettings,
    ZoneRequest, validate_absence,
};
use eos_thermal::thermalabsences::StoreIo;
use eos_time::datetime::DateTime;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

fn stamp(dt: &DateTime) -> Golden {
    common::encode(&from_datetime(dt.clone()))
}

fn provider(call: &Call, folder: &Path) -> Result<eos_thermal::Result<Golden>, Error> {
    let raw = plain(call.arg("settings")?)?;
    let ems = datetime(call.arg("ems")?)?;
    let mut histories = BTreeMap::new();
    for (key, segments) in call.arg("histories")?.as_map()?.iter() {
        histories.insert(key.clone(), samples(segments, key, "UTC")?);
    }
    let reads = RefCell::new(Vec::new());
    let reader = |key: &str, start: &DateTime, end: &DateTime| {
        reads
            .borrow_mut()
            .push(Golden::list([Golden::from(key), stamp(start), stamp(end)]));
        Ok(histories.get(key).map_or(&[][..], Vec::as_slice))
    };
    let mut writes = Vec::new();
    let mut write = |row: PresenceRecord| {
        writes.push(Golden::list([
            stamp(&row.date_time),
            Golden::map(row.values.map(|(k, v)| (k, support::optional(v)))),
        ]));
        Ok(())
    };
    if let Golden::Str(body) = call.arg("stored")? {
        fs::write(folder.join("presence-absences.json"), body).map_err(setup)?;
    }
    let fs = Fs::new(std::env::current_dir().map_err(setup)?);
    let path = PyPath::new(folder.as_os_str().as_bytes());
    let timezone = match call.arg("timezone")? {
        Golden::Null => None,
        t => Some(t.as_str()?),
    };
    let hours = support::number(call.arg("hours")?);
    let corrections = call
        .arg("corrections")?
        .as_list()?
        .iter()
        .map(plain)
        .collect::<Result<Vec<_>, _>>()?;
    let mut state = PresenceHistory::default();
    let settings = match PresenceSettings::validate(&raw) {
        Ok(s) => s,
        Err(e) => return Ok(Err(e)),
    };
    let inputs = PresenceHistoryInputs {
        settings: &settings,
        timezone,
        hours,
        ems_start_datetime: &ems,
        get_samples: &reader,
        fs: &fs,
        data_folder: &path,
        store_io: &|| StoreIo {
            uuid4: Box::new(|| [0; 16]),
            log_error: Box::new(|msg| panic!("{msg}")),
        },
    };
    for body in corrections {
        if let Err(e) = Correction::validate(&body).and_then(|c| state.set_correction(&settings, c))
        {
            return Ok(Err(e));
        }
    }
    let outcome = match call.arg("request")? {
        Golden::Null => state.update(&inputs, &mut write).map(|()| Golden::Null),
        req => {
            let now = DateTime::now(&tz::TzArg::Tz(tz::utc())).map_err(setup)?;
            let starts = req
                .get("starts")?
                .as_list()?
                .iter()
                .map(datetime)
                .collect::<Result<Vec<_>, _>>()?;
            let first = req.as_map()?.get("end").map(datetime).transpose()?;
            let absences = req
                .get("absences")?
                .as_list()?
                .iter()
                .map(|a| validate_absence(&plain(a)?).map_err(setup))
                .collect::<Result<Vec<_>, _>>()?;
            let request = ZoneRequest {
                zone: req.get("zone")?.as_str()?,
                now: &now,
                starts: &starts,
                first_interval_end: first.as_ref(),
                publish: req.get("publish")?.as_bool()?,
                absences: &absences,
            };
            state
                .forecast_zone(&inputs, &request, &mut write)
                .map(estimates)
        }
    };
    Ok(outcome.map(|result| {
        Golden::map([
            ("id", Golden::from(PROVIDER_ID)),
            ("enabled", Golden::Bool(settings.enabled())),
            ("keys", support::strs(&settings.configured_data_keys())),
            ("reads", Golden::List(reads.into_inner())),
            ("writes", Golden::List(writes)),
            (
                "updated",
                state.update_datetime.as_ref().map_or(Golden::Null, stamp),
            ),
            ("estimates", result),
            (
                "store",
                state.opened_store().map_or(Golden::Null, |s| {
                    Golden::Str(String::from_utf8_lossy(s.path().name()).into_owned())
                }),
            ),
        ])
    }))
}

#[test]
fn zone_publication() -> Result<(), Error> {
    let mut report = Report::new();
    for (i, call) in Case::load("presencehistory/provider")?
        .calls
        .iter()
        .enumerate()
    {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("presence-{}-{i}", std::process::id()));
        fs::create_dir(&folder).map_err(setup)?;
        let context = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(call.arg("now_us")?.as_i64()?),
        );
        let outcome = with_context(context, || provider(call, &folder));
        fs::remove_dir_all(&folder).map_err(setup)?;
        report.add(call.compare_outcome(outcome?.map(|v| close::within_bar(call.result(), v))));
    }
    report.finish();
    Ok(())
}
