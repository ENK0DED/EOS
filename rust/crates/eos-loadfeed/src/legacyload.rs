//! `server/rest/legacyload.py`: the load forecast of the deprecated `/gesamtlast` and
//! `/gesamtlast_simple` endpoints, calculated from the request alone.
use crate::loadakkudoktor::{Profile, load_data, stats};
use crate::support::hours;
use eos_data::{Result, timestamp::instant_us};
use eos_numeric::py;
use eos_time::{
    datetime::{DateTime, Units},
    duration::interval,
    timedelta::Num,
};
use std::collections::HashMap;

/// By how much the measured load differs from the profile \[W\], by kind of day (0: working
/// day, 1: weekend) and hour: from the last seven days, recent days with a higher weight.
fn adjustment(
    profile: &Profile,
    hourly_kwh: &[(DateTime, f64)],
    now: &DateTime,
) -> Result<[[f64; 24]; 2]> {
    let mut difference = [[0.; 24]; 2];
    let mut weights = difference;
    // By the instant: an hour that is given twice keeps its last value and first place.
    let mut hours_given: Vec<&(DateTime, f64)> = Vec::new();
    let mut places = HashMap::new();
    let mut latest: Option<(i64, usize)> = None;
    for hour in hourly_kwh {
        let instant = instant_us(&hour.0)?;
        let place = *places.entry(instant).or_insert(hours_given.len());
        if let Some(former) = hours_given.get_mut(place) {
            *former = hour;
        } else {
            hours_given.push(hour);
        }
        if latest.is_none_or(|(time, _)| instant > time) {
            latest = Some((instant, place));
        }
    }
    let Some((_, latest)) = latest else {
        return Ok(difference);
    };
    let end = hours(&hours_given[latest].0.start_of("hour")?, 1)?;
    let days = |n| {
        end.add(&Units {
            days: Num::Int(n),
            ..Units::default()
        })
    };
    if days(7)?.int_timestamp()? < now.int_timestamp()? {
        return Ok(difference); // It says nothing about the current load.
    }
    let first = days(-7)?.int_timestamp()?;
    for (start, energy) in hours_given {
        if start.int_timestamp()? < first {
            continue;
        }
        let weight = 1. / (interval(start, &end, false)?.days() + 1) as f64;
        let kind = usize::from(start.day_of_week() >= 5);
        let hour = start.n.hour as usize;
        difference[kind][hour] += (energy * 1000. - stats(profile, start)?[0]) * weight;
        weights[kind][hour] += weight;
    }
    for (row, weights) in difference.iter_mut().zip(weights) {
        for (x, weight) in row.iter_mut().zip(weights) {
            *x = if weight > 0. { *x / weight } else { 0. };
        }
    }
    Ok(difference)
}

/// The mean load of every hour from `start` to `end` (exclusive) \[W\], with the measured
/// hours (start in the time zone of the location, energy \[kWh\]) to adjust it by.
///
/// # Errors
///
/// A time beyond the supported range.
pub fn legacy_load_forecast(
    year_energy_kwh: f64,
    start: &DateTime,
    end: &DateTime,
    now: &DateTime,
    hourly_kwh: &[(DateTime, f64)],
) -> Result<Vec<f64>> {
    let profile = load_data(Some(year_energy_kwh))?;
    let adjustment = adjustment(&profile, hourly_kwh, now)?;
    let mut forecast = Vec::new();
    let mut hour = start.clone();
    let end = end.int_timestamp()?;
    while hour.int_timestamp()? < end {
        let difference = adjustment[usize::from(hour.day_of_week() >= 5)][hour.n.hour as usize];
        forecast.push(py::max(0., stats(&profile, &hour)?[0] + difference));
        hour = hours(&hour, 1)?;
    }
    Ok(forecast)
}
