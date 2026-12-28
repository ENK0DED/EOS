//! `prediction/pvforecastakkudoktorlocal.py:PVForecastAkkudoktorLocal`.

use crate::{
    AC, DC, NO_PLANES, Settings, bounds,
    calibration::{self, Measurements, MeterSource},
    index,
    settings::number,
    snow,
    weather::{self, Site},
};
use eos_data::{
    DataError, Result,
    sequence::DataSequence,
    timestamp::{datetime_in, datetime_utc, instant_us},
};
use eos_numeric::py;
use eos_pvfeed::records::replace_forecast;
use eos_pvlib::{
    location::{Location, lookup_altitude},
    prediction::pvforecastakkudoktorlocal as pv,
};
use eos_pydantic::value::Value;
use eos_requests::Transport;
use eos_time::datetime::DateTime;

/// The local backend shares its provider ID with the remote one.
pub const PROVIDER_ID: &str = "PVForecastAkkudoktor";

/// Input of the local forecast model.
pub struct LocalInputs<'a, M = Measurements<'a>> {
    /// Validated local settings.
    pub settings: &'a Settings,
    /// Planes in configuration order.
    pub planes: &'a [pv::Plane],
    /// Prediction horizons and location.
    pub site: &'a Site,
    /// Run start, UTC microseconds.
    pub start: i64,
    /// PV production readings and energy conversion.
    pub measurements: M,
    /// Retry delay in seconds.
    pub delay: &'a dyn Fn(u64),
}

/// `_forecast_frame` columns, one entry per weather row.
#[derive(Default, Debug)]
pub struct Frame {
    /// Record labels, UTC microseconds.
    pub times: Vec<i64>,
    /// Plant DC watts.
    pub dc: Vec<f64>,
    /// Plant AC watts.
    pub ac: Vec<f64>,
    /// Apparent solar elevation in degrees.
    pub elevation: Vec<f64>,
    /// Solar azimuth in degrees.
    pub azimuth: Vec<f64>,
    /// Rows that lack the irradiance by day, empty if there is none. Their power is too
    /// low until [`forecast_frame`] ends, then NaN.
    pub unknown: Vec<bool>,
    /// Intervals excluded from calibration for snow.
    pub possible: Option<Vec<bool>>,
    /// Modelled snow coverage after weighting the planes.
    pub coverage: Option<Vec<f64>>,
}

impl Frame {
    pub(crate) fn validate(&self) -> Result<()> {
        let n = self.times.len();
        bounds(n, 1)?;
        if self.ac.len() != n
            || self.azimuth.len() != n
            || (!self.dc.is_empty() && self.dc.len() != n)
            || (!self.unknown.is_empty() && self.unknown.len() != n)
            || self.possible.as_ref().is_some_and(|v| v.len() != n)
            || self.times.windows(2).any(|p| p[0] >= p[1])
            || self.times.iter().any(|t| t.checked_mul(1000).is_none())
        {
            return Err(DataError::value("Invalid PV model columns or time grid"));
        }
        Ok(())
    }
    /// Whether the irradiance of any of the rows is unknown.
    pub(crate) fn lacks_irradiance(&self, rows: std::ops::Range<usize>) -> bool {
        self.unknown
            .get(rows)
            .is_some_and(|rows| rows.contains(&true))
    }
    pub(crate) fn starts(&self, s: &Settings) -> Result<Vec<i64>> {
        self.validate()?;
        Ok(self
            .times
            .iter()
            .map(|t| if s.shift { *t } else { *t - s.step() })
            .collect())
    }
}

/// Installed AC capacity and the sum of each plane's smaller peak and inverter rating.
pub fn capacities(planes: &[pv::Plane]) -> (f64, f64) {
    let mut installed = 0.0;
    let mut peak = 0.0;
    for plane in planes {
        let module = plane.peakpower.map(|v| v * 1000.0);
        let ac = plane.inverter_paco.or(module).unwrap_or(0.0);
        installed += ac;
        peak += py::min(ac, module.unwrap_or(ac));
    }
    (installed, peak)
}

/// Run the uncorrected plane chain and optionally apply calibration and snow feedback.
pub fn forecast_frame(
    inputs: &LocalInputs<'_, impl MeterSource>,
    data: &Value,
    calibrate: bool,
) -> Result<Frame> {
    let s = inputs.settings;
    let mut weather = weather::weather_frame(s, data)?;
    let n = weather.times.len();
    bounds(n, inputs.planes.len())?;
    // eos-pvlib interpolates a copy of the complete horizon for each row.
    let points = inputs.planes.iter().fold(0_usize, |sum, p| {
        sum.saturating_add(p.userhorizon.as_ref().map_or(0, Vec::len))
    });
    if n.saturating_mul(points) > 64_000_000 {
        return Err(DataError::not_supported(
            "PV horizon interpolation too large",
        ));
    }
    let (latitude, longitude) = inputs.site.coordinates()?;
    let Value::Dict(raw) = data else {
        return Err(DataError::value("Expected an object"));
    };
    let altitude = match raw.get_str("elevation") {
        None | Some(Value::None) => inputs
            .site
            .altitude_raw
            .map(lookup_altitude)
            .ok_or_else(|| DataError::value("Missing pvlib altitude grid cell"))?,
        Some(value) => number(value).ok_or_else(|| DataError::value("Invalid elevation"))?,
    };
    let location = Location {
        latitude,
        longitude,
        altitude,
    };
    let g = pv::forecast_geometry(&index(&weather.times)?, s.minutes, &location)
        .map_err(|e| DataError::value(e.to_string()))?;
    let unknown =
        weather::fill_irradiance_gaps(s, &mut weather, &g.solar_position.apparent_elevation)?;
    let [temp, _, wind, ghi, dhi, dni] = &weather.columns;
    let columns = pv::Weather {
        shortwave_radiation: ghi,
        diffuse_radiation: dhi,
        direct_normal_irradiance: dni,
        temperature_2m: temp,
        wind_speed_10m: wind,
    };
    let mut ac = vec![0.0; n];
    let mut dc = vec![0.0; n];
    let mut planes = Vec::new();
    for p in inputs.planes {
        let power = pv::plane_power_and_poa(
            &s.model,
            p,
            &columns,
            &g.solar_position,
            &g.dni_extra,
            &g.airmass_relative,
        );
        for (total, v) in dc.iter_mut().zip(&power.dc_power) {
            *total += v;
        }
        for (total, v) in ac.iter_mut().zip(&power.ac_power) {
            *total += v;
        }
        if s.snow && calibrate {
            let (tilt, _) = pv::tracked_orientation(p, &g.solar_position);
            planes.push(snow::Plane {
                clear: power.ac_power,
                poa: power.poa_global,
                tilt,
            });
        }
    }
    let possible = weather.snow.as_ref().map(|w| {
        w.depth
            .iter()
            .zip(&w.fall)
            .map(|(&depth, &fall)| depth >= s.depth || fall > 0.0)
            .collect()
    });
    let times = weather
        .times
        .iter()
        .map(|t| if s.shift { *t - s.step() } else { *t })
        .collect();
    let mut frame = Frame {
        times,
        dc,
        ac,
        elevation: g.solar_position.apparent_elevation,
        azimuth: g.solar_position.azimuth,
        unknown,
        possible,
        coverage: None,
    };
    if calibrate {
        correct(inputs, &mut frame, &weather, planes)?;
    }
    for ((dc, ac), &unknown) in frame.dc.iter_mut().zip(&mut frame.ac).zip(&frame.unknown) {
        if unknown {
            (*dc, *ac) = (f64::NAN, f64::NAN);
        }
    }
    Ok(frame)
}

/// Calibration and snow coverage of `_forecast_frame`.
fn correct(
    inputs: &LocalInputs<'_, impl MeterSource>,
    frame: &mut Frame,
    weather: &weather::Weather,
    mut planes: Vec<snow::Plane>,
) -> Result<()> {
    let s = inputs.settings;
    let meters = &inputs.measurements;
    let zone = inputs.site.timezone.as_deref().unwrap_or("UTC");
    let calibration_days = if s.calibrate { s.history() } else { 0 };
    let snow_days = if s.snow && s.feedback { s.lookback } else { 0 };
    let days = calibration_days.max(snow_days);
    let period = if days > 0
        && let (Some(&first), Some(&last)) = (weather.times.first(), weather.times.last())
    {
        // A meter lookback can overlap the model only if its end reaches the
        // first slot and its start precedes the final slot's end. Weather
        // timestamps denote slot ends. Frame::starts subtracts one step
        // unless the frame already took that shift when it was built. Keep the
        // entire lookback for resolution selection, even before the model.
        let earliest = calibration::lookback_start(first - s.step(), days, zone)?;
        let latest = calibration::lookback_start(last, -days, zone)?;
        meters
            .period_in(earliest..latest)?
            .filter(|&(start, end)| end >= first && start < last && end < latest)
    } else {
        None
    };
    let (capacity, peak) = capacities(inputs.planes);
    if let Some(fit) = calibration::fit(s, frame, meters, period, capacity, zone)? {
        let raw = frame.ac.clone();
        calibration::apply_calibration(frame, &fit.factors, capacity, Some(fit.global), zone)?;
        for p in &mut planes {
            for ((v, &before), &after) in p.clear.iter_mut().zip(&raw).zip(&frame.ac) {
                if before > 0.0 {
                    *v *= after / before;
                }
            }
        }
    }
    if let Some(w) = &weather.snow
        && !planes.is_empty()
    {
        snow::assume_usual_sun(frame, &mut planes);
        let observations = snow::observations(s, frame, meters, period, peak, zone)?;
        let temp = &weather.columns[0];
        let coverage = snow::simulate_snow_coverage(s, w, temp, &planes, &observations, peak)?;
        snow::apply(frame, &planes, coverage);
    }
    Ok(())
}

fn usable(sequence: &mut DataSequence, start: i64) -> Result<bool> {
    let (dates, values) = sequence.key_to_lists(AC, Some(&datetime_utc(start)?), None, true)?;
    for (date, value) in dates.iter().zip(&values) {
        if instant_us(date)? >= start && number(value).is_some_and(f64::is_finite) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `_update_local_data`: retain a previous finite forecast only on request failure.
/// Return the new update time, or None when no records changed.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &LocalInputs<'_>,
    transport: &dyn Transport,
) -> Result<Option<DateTime>> {
    update_with_request(sequence, inputs, || {
        weather::request_local_forecast(inputs.settings, inputs.site, transport, inputs.delay)
    })
}

/// Run the local backend with the prediction registry's request cache and live meters.
pub fn update_with_request(
    sequence: &mut DataSequence,
    inputs: &LocalInputs<'_, impl MeterSource>,
    request: impl FnOnce() -> Result<Value>,
) -> Result<Option<DateTime>> {
    if inputs.planes.is_empty() {
        return Err(DataError::value(NO_PLANES));
    }
    let data = match request() {
        Ok(data) => data,
        Err(_) if usable(sequence, inputs.start)? => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut frame = forecast_frame(inputs, &data, true)?;
    if frame.ac.iter().any(|v| v.is_nan()) {
        // Keep what an earlier forecast says there. Without one the value stays missing.
        for (key, values) in [(DC, &mut frame.dc), (AC, &mut frame.ac)] {
            let held = sequence.key_to_raw_series(key, None, None, true)?;
            let powers = held.values.as_floats();
            for (time, value) in frame.times.iter().zip(values) {
                if value.is_nan()
                    && let Ok(row) = held.index.binary_search(time)
                {
                    *value = powers[row];
                }
            }
        }
    }
    let mut slots = Vec::with_capacity(frame.times.len());
    for ((&time, dc), ac) in frame.times.iter().zip(frame.dc).zip(frame.ac) {
        if !dc.is_nan() && !ac.is_nan() {
            slots.push((
                datetime_utc(time)?,
                vec![
                    (DC.into(), Value::Float(py::round_digits(dc, 1))),
                    (AC.into(), Value::Float(py::round_digits(ac, 1))),
                ],
            ));
        }
    }
    replace_forecast(sequence, slots)?;
    Ok(Some(datetime_in(
        eos_time::context::now_us(),
        inputs.site.timezone.as_deref().unwrap_or("UTC"),
    )?))
}
