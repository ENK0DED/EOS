//! Native selection and publication boundary around prediction/weather*.py providers.

use super::{field, site, sky, update_pvlib};
use eos_config::config::ConfigEos;
use eos_data::{
    DataError, Result,
    record::DataRecord,
    sequence::DataSequence,
    timestamp::{datetime_in, datetime_utc, instant_us, now},
};
use eos_prediction::{Prediction, Update, Window, request_config_context};
use eos_pvlocal::{pvlib, weather::Site};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use eos_weather::{
    weatherabc::WeatherInputs, weatherbrightsky, weatherclearoutside, weatheropenmeteo,
};
use serde_json::{Value as Json, json};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

/// Module of the messages about the choice of the source, below `akkudoktoreos`.
const MODULE: &str = "prediction.weatherabc";
const HOUR: i64 = 3_600_000_000;
const SERVICES: [&str; 3] = [
    weatheropenmeteo::PROVIDER_ID,
    weatherbrightsky::PROVIDER_ID,
    weatherclearoutside::PROVIDER_ID,
];

fn selected(c: &ConfigEos) -> Option<&str> {
    field(c, "weather", "provider").as_str_like()
}

fn needs_pvlib(c: &ConfigEos) -> bool {
    pvlib::enabled(field(c, "pvforecast", "provider").as_str_like())
}

fn context(c: &ConfigEos) -> Result<String> {
    request_config_context(
        c,
        &[
            "general/latitude",
            "general/longitude",
            "general/timezone",
            "weather/provider",
            "prediction/weather_fallback_providers",
            "prediction/weather_max_age_hours",
            "prediction/hours",
            "prediction/historic_hours",
            "pvforecast/provider",
        ],
    )
}

/// Health and the last accepted snapshot belong to one prediction registry.
#[derive(Clone, Default)]
pub struct WeatherStatus(Rc<RefCell<Health>>);

#[derive(Default)]
struct Health {
    context: String,
    last: Option<Rc<Forecast>>,
    outcome: Outcome,
}

#[derive(Default)]
enum Outcome {
    #[default]
    Waiting,
    Ready,
    Fallback(String),
    Stale(String),
    Error(String),
}

struct Forecast {
    source: &'static str,
    fetched: DateTime,
    first: i64,
    end: i64,
    rows: Vec<DataRecord>,
}

/// Install online weather and PVLib with a handle to the current weather health.
pub fn register_with_status(prediction: &mut Prediction) -> Result<WeatherStatus> {
    let status = WeatherStatus::default();
    for id in SERVICES {
        let handle = status.clone();
        prediction.set_updater(id, move |u| {
            // A forced bulk update also visits disabled services. It must not
            // send the location, populate another namespace or change health.
            if selected(u.inputs.config) != Some(u.id) {
                return Ok(());
            }
            handle.0.borrow_mut().refresh(u)
        })?;
    }
    let handle = status.clone();
    let mut reported = pvlib::Reported::default();
    prediction.set_updater(pvlib::PROVIDER_ID, move |u| {
        // The registry continues after errors. Don't let PVLib interpolate a
        // new prediction from retained history or a different site's weather.
        if selected(u.inputs.config).is_some_and(|id| SERVICES.contains(&id))
            && !handle.0.borrow().usable(u)?
        {
            invalidate(&mut u.base.sequence, u.inputs.start, HOUR / 4)?;
            return Err(DataError::value("PVLib needs a complete weather forecast"));
        }
        update_pvlib(u, &mut reported)
    })?;
    Ok(status)
}

impl WeatherStatus {
    /// Last refresh outcome for the current selection. Times are UTC and
    /// remaining hours count elapsed time to the exclusive end of coverage.
    pub fn summary(&self, c: &ConfigEos) -> Json {
        let provider = selected(c);
        let health = self.0.borrow();
        let current = provider.is_some_and(|id| SERVICES.contains(&id))
            && context(c).is_ok_and(|key| key == health.context);
        let last = health.last.as_ref().filter(|_| current);
        let active = last
            .filter(|_| !matches!(health.outcome, Outcome::Error(_)))
            .map(|f| f.source);
        let (state, reason) = match (provider, &health.outcome) {
            (None, _) => ("disabled", None),
            (Some("WeatherImport"), _) => ("import", None),
            _ if !current => ("waiting", None),
            (_, Outcome::Waiting) => ("waiting", None),
            (_, Outcome::Ready) => ("ready", None),
            (_, Outcome::Fallback(reason)) => ("fallback", Some(reason)),
            (_, Outcome::Stale(reason)) => ("stale", Some(reason)),
            (_, Outcome::Error(reason)) => ("error", Some(reason)),
        };
        let iso = |t| datetime_utc(t).ok()?.to_iso8601_string().ok();
        json!({
            "state": state,
            "provider": provider,
            "active_provider": active,
            "last_success_at": last.and_then(|f| iso(instant_us(&f.fetched).ok()?)),
            "coverage_end": last.and_then(|f| iso(f.end)),
            "remaining_hours": last.and_then(|f| {
                let left = f.end - instant_us(&now().ok()?).ok()?;
                Some(left.max(0) as f64 / HOUR as f64)
            }),
            "reason": reason,
        })
    }
}

// Drop even the interval that overlaps an off-grid run start. Database keys
// have whole-second resolution. Keep the hour ending exactly at the start.
fn invalidate(sequence: &mut DataSequence, start: Option<&DateTime>, interval: i64) -> Result<()> {
    let since = start
        .map(|dt| datetime_utc(instant_us(dt)? - interval + 1_000_000))
        .transpose()?;
    sequence.delete_by_datetime(since.as_ref(), None)?;
    Ok(())
}

fn max_age(c: &ConfigEos) -> i64 {
    match field(c, "prediction", "weather_max_age_hours") {
        Value::Int(n) => n.as_i64().unwrap_or(0) * HOUR,
        _ => 0,
    }
}

struct Horizon {
    start: DateTime,
    first: i64,
    end: i64,
    keep: i64,
    solar: bool,
}

impl Horizon {
    fn new(u: &Update<'_, '_>, site: &Site) -> Result<Self> {
        let hours = site
            .hours
            .filter(|h| (1..=8784).contains(h))
            .ok_or_else(|| DataError::value("Weather requires a horizon of 1 to 8784 hours"))?;
        let (start, window) = match u.inputs.start {
            Some(start) => (start.clone(), u.window.clone()),
            None => {
                // A standalone refresh can precede the first EMS run.
                let local = datetime_in(
                    instant_us(&now()?)?,
                    site.timezone.as_deref().unwrap_or("UTC"),
                )?;
                let start = local.start_of("hour")?;
                let window = Window::new(u.inputs.config, Some(&start), 0)?;
                (start, window)
            }
        };
        let first = instant_us(&start)?;
        let mut end = window
            .end_datetime
            .as_ref()
            .map(instant_us)
            .transpose()?
            .unwrap_or(first);
        let solar = needs_pvlib(u.inputs.config);
        // The registry follows the wall clock. PVLib additionally requests
        // elapsed hours, which extend further on the spring transition.
        if solar {
            end = end.max(first + hours * HOUR);
        }
        if end <= first {
            return Err(DataError::value("Empty weather horizon"));
        }
        Ok(Self {
            start,
            first,
            end,
            solar,
            keep: window
                .keep_datetime
                .as_ref()
                .map(instant_us)
                .transpose()?
                .unwrap_or(first),
        })
    }
}

impl Forecast {
    fn covers(&self, horizon: &Horizon) -> bool {
        self.first <= horizon.first && self.end >= horizon.end
    }

    fn age(&self) -> Result<i64> {
        Ok(instant_us(&now()?)? - instant_us(&self.fetched)?)
    }

    fn publish(&self, u: &mut Update<'_, '_>, horizon: &Horizon) -> Result<()> {
        // Replace entire rows, including absent optional fields. Keep history
        // outside the replacement and never reinsert expired hours on reuse.
        let skip = ((horizon.keep - self.first).max(0) / HOUR) as usize;
        let rows = &self.rows[skip..];
        u.base
            .sequence
            .delete_by_datetime(rows.first().and_then(DataRecord::date_time), None)?;
        for row in rows {
            u.base.sequence.insert_by_datetime(row.clone())?;
        }
        u.base.update_datetime = Some(self.fetched.clone());
        Ok(())
    }
}

fn required(row: &DataRecord, solar: bool) -> bool {
    let finite = |key| matches!(row.model().and_then(|m| m.get(key)), Some(Value::Float(x)) if x.is_finite());
    // Thermal planning requires temperature. Humidity is optional. Only
    // these four additional columns are read by the PVLib model chain.
    finite("weather_temp_air")
        && (!solar
            || [
                "weather_wind_speed",
                "weather_ghi",
                "weather_dhi",
                "weather_dni",
            ]
            .into_iter()
            .all(finite))
}

fn candidate(
    u: &Update<'_, '_>,
    site: &Site,
    horizon: &Horizon,
    source: &'static str,
    cached: Option<&Rc<Forecast>>,
) -> Result<Rc<Forecast>> {
    let update = match source {
        weatherbrightsky::PROVIDER_ID => weatherbrightsky::update,
        weatherclearoutside::PROVIDER_ID => weatherclearoutside::update_rolling,
        weatheropenmeteo::PROVIDER_ID => weatheropenmeteo::update,
        _ => return Err(DataError::value("Unknown weather service")),
    };
    let cell = match (source, site.latitude, site.longitude) {
        (weatheropenmeteo::PROVIDER_ID, _, _) => None,
        (_, Some(lat), Some(lon)) => Some(sky(lat, lon)?),
        _ => None,
    };
    let time = Cell::new(None);
    let inputs = WeatherInputs {
        latitude: site.latitude,
        longitude: site.longitude,
        timezone: site.timezone.as_deref(),
        start: horizon.start.clone(),
        hours: site.hours,
        sky: cell,
        registry: u.inputs.cache,
        // A raw cache hit has no fetch timestamp. Only trust one backed by
        // a known successful request for this source and configuration.
        force_update: u.force_update || cached.is_none(),
        update_datetime: &time,
    };
    let mut staged = DataSequence::new(u.base.sequence.record_class().clone(), source);
    staged.settings = u.base.sequence.settings.clone();
    update(&mut staged, &inputs, u.inputs.transport)?;
    let Some(fetched) = time.into_inner() else {
        // A shared cache may hold another context during a settings switch.
        // Reuse only the already verified rows associated with our timestamp.
        return cached
            .cloned()
            .ok_or_else(|| DataError::value("Unknown weather fetch time"));
    };
    // Inspect native hours before resampling. Derived water-only rows must
    // never close a gap. Stop at the first incomplete interval after start.
    let mut rows = Vec::new();
    let mut end = horizon.first;
    for row in staged.records()? {
        let Some(date) = row.date_time() else {
            continue;
        };
        let t = instant_us(date)?;
        if t < horizon.keep && t + HOUR <= horizon.first || !required(row, horizon.solar) {
            continue;
        }
        if !rows.is_empty() && t != end {
            if end > horizon.first {
                break;
            }
            rows.clear();
        }
        if rows.is_empty() && t > horizon.first {
            break;
        }
        rows.push(row.clone());
        end = t + HOUR;
    }
    let first = end - rows.len() as i64 * HOUR;
    Ok(Rc::new(Forecast {
        source,
        fetched,
        first,
        end,
        rows,
    }))
}

impl Health {
    fn usable(&self, u: &Update<'_, '_>) -> Result<bool> {
        let Some(last) = &self.last else {
            return Ok(false);
        };
        if matches!(self.outcome, Outcome::Error(_)) || context(u.inputs.config)? != self.context {
            return Ok(false);
        }
        if matches!(self.outcome, Outcome::Stale(_))
            && !(0..=max_age(u.inputs.config)).contains(&last.age()?)
        {
            return Ok(false);
        }
        let horizon = Horizon::new(u, &site(u)?)?;
        Ok(last.covers(&horizon))
    }

    fn refresh(&mut self, u: &mut Update<'_, '_>) -> Result<()> {
        // Never expose arbitrary provider, settings or store error text via
        // health. Only the explicit outcomes below contain public reasons.
        self.outcome = self.try_sources(u).unwrap_or_else(|_| {
            Outcome::Error(
                "Could not prepare or publish weather data. Check settings and storage.".into(),
            )
        });
        if let Outcome::Error(reason) = &self.outcome {
            invalidate(&mut u.base.sequence, u.inputs.start, HOUR)?;
            if needs_pvlib(u.inputs.config) {
                let pv = u.others.provider_by_id(pvlib::PROVIDER_ID)?;
                invalidate(&mut pv.sequence, u.inputs.start, HOUR / 4)?;
            }
            return Err(DataError::value(reason));
        }
        Ok(())
    }

    fn try_sources(&mut self, u: &mut Update<'_, '_>) -> Result<Outcome> {
        let c = u.inputs.config;
        let key = context(c)?;
        if self.context != key {
            self.context = key;
            self.last = None;
            u.base.update_datetime = None;
        }
        let site = site(u)?;
        let Ok(horizon) = Horizon::new(u, &site) else {
            return Ok(Outcome::Error(
                "Check the weather start time and set a forecast horizon of 1 to 8784 hours."
                    .into(),
            ));
        };
        let mut order = vec![u.id];
        if let Value::List(ids) = field(c, "prediction", "weather_fallback_providers") {
            for id in ids.iter().filter_map(Value::as_str_like) {
                if !order.contains(&id) {
                    order.push(id);
                }
            }
        }
        let mut failures = Vec::new();
        for id in order {
            let Some(source) = SERVICES.into_iter().find(|&s| s == id) else {
                continue;
            };
            let cached = self.last.as_ref().filter(|f| {
                matches!(self.outcome, Outcome::Ready | Outcome::Fallback(_))
                    && f.source == source
                    && f.covers(&horizon)
                    && f.age().is_ok_and(|age| (0..HOUR).contains(&age))
            });
            match candidate(u, &site, &horizon, source, cached) {
                Ok(f) if f.covers(&horizon) => {
                    f.publish(u, &horizon)?;
                    self.last = Some(f);
                    return Ok(if failures.is_empty() {
                        Outcome::Ready
                    } else {
                        Outcome::Fallback(failures.join(". "))
                    });
                }
                Ok(_) => {
                    let reason =
                        format!("{source} lacks continuous hourly coverage or required fields");
                    eos_log::warning!(MODULE, "{reason}");
                    failures.push(reason);
                }
                // The log says why. The health only names the kind.
                Err(e) => {
                    let reason = format!("{source} request or response failed");
                    eos_log::warning!(MODULE, "{reason}: {}", e.log_str());
                    failures.push(reason);
                }
            }
        }
        let max_age = max_age(c);
        if let Some(last) = &self.last
            && max_age > 0
        {
            if !(0..=max_age).contains(&last.age()?) {
                failures.push("Previous forecast outside the allowed age".into());
            } else if !last.covers(&horizon) {
                failures.push("Previous forecast no longer covers the horizon".into());
            } else {
                last.publish(u, &horizon)?;
                return Ok(Outcome::Stale(failures.join(". ")));
            }
        }
        Ok(Outcome::Error(failures.join(". ")))
    }
}
