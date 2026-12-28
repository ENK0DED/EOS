//! Bind provider requests and measurement reads to prediction/prediction.py.
use crate::{cached, hours, settings, start};
use eos_data::{DataError, Result};
use eos_loadfeed::{
    loadakkudoktor::{self as load, LoadInputs, Meter},
    loadvrm,
    support::{datetime, field, list, number, section},
};
use eos_prediction::Update;
use eos_pvfeed::{PlaneInputs, akkudoktor, forecastsolar, homeassistant, pvnode, solcast, vrm};
use eos_pydantic::value::Value;
use eos_requests::Transport;
use eos_time::{datetime::DateTime, datetimeutil::Input};

/// `reported` is the end of the load meters last reported as stale.
pub(super) fn profile(u: &mut Update<'_, '_>, reported: &mut Option<i64>) -> Result<()> {
    let config = u.inputs.config;
    let settings = settings(config, "load")?;
    let start = start(u)?;
    let hours = hours(u)?;
    let adjusted = u.id == load::ADJUSTED_ID;
    let year_energy = field(
        section(settings, "loadakkudoktor")?,
        "loadakkudoktor_year_energy_kwh",
    );
    if number(year_energy).is_none() {
        // Without the energy nothing else is read.
        load::load_data(None)?;
    }
    let mut keys = Vec::new();
    if adjusted {
        let measurement = config.section("measurement").unwrap_or(&Value::None);
        keys.extend(
            list(field(measurement, "load_emr_keys"))
                .iter()
                .filter_map(Value::as_str_like)
                .map(str::to_owned),
        );
    }
    let measurement = &mut u.inputs.measurement;
    let mut period = if keys.is_empty() {
        None
    } else {
        measurement.keys_common_period(&keys, u.id)?
    };
    // Bucket hourly corrections in the installation zone even when a new
    // measurement sequence has no timezone yet.
    if let Some(p) = &mut period {
        let zone = eos_time::tz::TzArg::Name(
            u.base
                .sequence
                .settings
                .timezone
                .clone()
                .unwrap_or_else(|| "UTC".into()),
        );
        p.first = p.first.in_timezone(&zone)?;
        p.last = p.last.in_timezone(&zone)?;
    }
    let mut readings = Ok(Vec::new());
    if let Some(p) = &period
        && let Some((from, end)) = load::measurement_window(start, &p.first, &p.last)?
    {
        readings = match measurement.load_total_kwh(Some(&from), Some(&end), None) {
            Ok(values) => Ok(values),
            Err(e) if e.is_value_error() => Err(e.message),
            Err(e) => return Err(e),
        };
    }
    let zone = u.base.sequence.settings.timezone.clone();
    let input = LoadInputs {
        settings,
        start,
        hours,
        zone: zone.as_deref(),
        keys: &keys,
        meter: period.as_ref().map(|p| Meter {
            first: &p.first,
            last: &p.last,
            readings: readings.as_deref().map_err(String::as_str),
        }),
    };
    let update = if adjusted {
        load::update_adjusted
    } else {
        load::update
    };
    let (stamp, feedback) = update(&mut u.base.sequence, &input, u.inputs.transport)?;
    if let Some(p) = period.as_ref().filter(|_| feedback.stale) {
        load::report_stale(reported, &p.last_key, &p.last)?;
    }
    if let Some(message) = &feedback.failure {
        measurement.report_conversion_failure(u.id, message);
    } else if feedback.window.is_some() {
        measurement.clear_conversion_failure(u.id);
    }
    u.base.update_datetime = Some(stamp);
    Ok(())
}

pub(super) fn victron(u: &mut Update<'_, '_>) -> Result<()> {
    let solar = u.id == vrm::ID;
    let zone = u.base.sequence.settings.timezone.clone();
    let input = loadvrm::VrmInputs {
        settings: settings(u.inputs.config, if solar { "pvforecast" } else { "load" })?,
        start: start(u)?,
        hours: hours(u)?,
        zone: zone.as_deref(),
    };
    let update = if solar {
        vrm::update_tracked
    } else {
        loadvrm::update_tracked
    };
    let stamp = update(
        &mut u.base.sequence,
        &input,
        u.inputs.transport,
        &mut u.base.update_datetime,
    )?;
    u.base.update_datetime = Some(stamp);
    Ok(())
}

pub(super) fn home_assistant(
    u: &mut Update<'_, '_>,
    entity: &impl Fn(&dyn Transport, Option<&str>, Option<&str>, &str) -> Result<Value>,
) -> Result<()> {
    let settings = settings(u.inputs.config, "pvforecast")?;
    let ha = section(settings, "homeassistant")?;
    let text = |name| field(ha, name).as_str_like();
    let state = entity(
        u.inputs.transport,
        text("base_url"),
        text("token"),
        text("entity_id").unwrap_or_default(),
    )?;
    let zone = u.base.sequence.settings.timezone.clone();
    let input = homeassistant::HomeAssistantInputs {
        settings,
        start: u.inputs.start,
        hours: hours(u)?,
        zone: zone.as_deref(),
        supervisor_token: None,
        entity_state: Some(&state),
    };
    u.base.update_datetime = Some(homeassistant::update(
        &mut u.base.sequence,
        &input,
        u.inputs.transport,
    )?);
    Ok(())
}

fn planes<'a>(
    config: &'a eos_config::config::ConfigEos,
    zone: Option<&'a str>,
) -> Result<PlaneInputs<'a>> {
    let general = settings(config, "general")?;
    Ok(PlaneInputs {
        settings: settings(config, "pvforecast")?,
        latitude: general.get("latitude").and_then(number),
        longitude: general.get("longitude").and_then(number),
        zone,
    })
}

// The provider can return an old forecast for identical coordinates.
// Keep all planes at the same location and change that location once per
// UTC forecast hour. Site coordinates and slot are reproducible on replay.
fn latitude_offset(lat: f64, lon: f64, start_us: i64) -> Result<f64> {
    let hour = eos_data::timestamp::floor_div(start_us, 3_600_000_000);
    let key = format!("akkudoktor:{lat}:{lon}:{hour}");
    let digest = eos_cache::digest::sha256_hex(key.as_bytes());
    let draw = u32::from_str_radix(&digest[..8], 16)
        .map_err(|_| DataError::runtime("Cannot derive forecast location"))?;
    let delta = f64::from(draw % 1001) / 1_000_000.;
    Ok(if lat + delta > 90. { -delta } else { delta })
}

/// Remote branch of pvforecastakkudoktor.py:_update_data. A cache hit
/// reapplies records but leaves the time of the last real fetch intact.
pub fn remote_akkudoktor(u: &mut Update<'_, '_>) -> Result<()> {
    let zone = u.base.sequence.settings.timezone.clone();
    let site = planes(u.inputs.config, zone.as_deref())?;
    akkudoktor::check_planes(site.settings)?;
    akkudoktor::warn_remote();
    let start = start(u)?;
    let offset = latitude_offset(
        site.latitude.unwrap_or_default(),
        site.longitude.unwrap_or_default(),
        eos_data::timestamp::instant_us(start)?,
    )?;
    let input = akkudoktor::AkkudoktorInputs {
        site,
        start,
        hours: hours(u)?,
        latitude_offset: &|| offset,
    };
    let mut stamp = None;
    let data = cached(u, akkudoktor::CACHE_PATHS, || {
        let model = akkudoktor::forecast(&input, u.inputs.transport)?;
        stamp = Some(datetime(Input::None, input.site.zone)?);
        // File cache stores primitive data, never a live model instance.
        u.inputs
            .config
            .value_json_data(&model)
            .map_err(DataError::from_model)
    });
    if stamp.is_some() {
        u.base.update_datetime = stamp;
    }
    akkudoktor::apply(&mut u.base.sequence, &input, &data?)
}

fn slots(body: Value) -> Result<forecastsolar::Slots> {
    let Value::List(rows) = body else {
        return Err(invalid_slots());
    };
    rows.iter()
        .map(|row| match list(row) {
            [Value::Int(t), Value::Float(p)] => Ok((t.as_i64().ok_or_else(invalid_slots)?, *p)),
            _ => Err(invalid_slots()),
        })
        .collect()
}
fn invalid_slots() -> DataError {
    DataError::value("Invalid cached Forecast.Solar slots")
}

pub(super) fn site(u: &mut Update<'_, '_>) -> Result<()> {
    let zone = u.base.sequence.settings.timezone.clone();
    let site = planes(u.inputs.config, zone.as_deref())?;
    let transport = u.inputs.transport;
    let mut stamp: Option<DateTime> = None;
    let result = match u.id {
        forecastsolar::ID => cached(u, forecastsolar::CACHE_PATHS, || {
            let slots = forecastsolar::forecast(&site, transport)?;
            stamp = Some(datetime(Input::None, site.zone)?);
            Ok(Value::List(
                slots
                    .into_iter()
                    .map(|(t, p)| Value::List(vec![t.into(), p.into()]))
                    .collect(),
            ))
        }),
        pvnode::ID => cached(u, pvnode::CACHE_PATHS, || {
            let body = pvnode::forecast(&site, transport)?;
            stamp = Some(datetime(Input::None, site.zone)?);
            Ok(body)
        }),
        solcast::ID => cached(u, solcast::CACHE_PATHS, || {
            let body = solcast::forecast(
                &solcast::SolcastInputs {
                    settings: site.settings,
                    zone: site.zone,
                },
                transport,
            )?;
            stamp = Some(datetime(Input::None, site.zone)?);
            Ok(body)
        }),
        _ => return Err(DataError::value("Unknown PV site provider")),
    };
    if stamp.is_some() {
        u.base.update_datetime = stamp;
    }
    let body = result?;
    match u.id {
        forecastsolar::ID => forecastsolar::apply(&mut u.base.sequence, slots(body)?)?,
        pvnode::ID => pvnode::apply(&mut u.base.sequence, &body, zone.as_deref())?,
        _ => solcast::apply(&mut u.base.sequence, &body)?,
    }
    u.base.update_datetime = Some(datetime(Input::None, zone.as_deref())?);
    Ok(())
}

#[test]
fn reproducible_site_and_hour() -> Result<()> {
    let hour = 3_600_000_000;
    assert_eq!(latitude_offset(50., 10., 0)?, 0.000664);
    assert_eq!(latitude_offset(50., 10., hour - 1)?, 0.000664);
    assert_eq!(latitude_offset(50., 10., hour)?, 0.000438);
    assert_ne!(latitude_offset(50., 11., 0)?, 0.000664);
    for lat in [-90., -40., 50., 89.99999, 90.] {
        for h in -24..24 {
            let delta = latitude_offset(lat, 10., h * hour)?;
            assert!(delta.abs() <= 0.001);
            assert!((-90. ..=90.).contains(&(lat + delta)));
        }
    }
    Ok(())
}
