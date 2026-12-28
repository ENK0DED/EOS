//! Stepwise NREL coverage and measurement feedback of `pvforecastakkudoktorlocal.py`.

use crate::{
    HOUR, MAX_CELLS, MINUTE, MODULE, Settings, bounds,
    calibration::{Common, Consumer, Sum, samples},
    local::Frame,
    weather::Snow,
};
use eos_data::{DataError, Result, timestamp::floor_div};
use eos_numeric::np;
use eos_pvlib::npmath::sind;
use std::collections::BTreeMap;

/// Plane columns consumed by the snow model, in forecast order.
pub struct Plane {
    /// Clean AC power after calibration, watts.
    pub clear: Vec<f64>,
    /// Global irradiance on the plane, W/m².
    pub poa: Vec<f64>,
    /// Tracked or fixed tilt, degrees.
    pub tilt: Vec<f64>,
}

/// First row, exclusive end and measured energy (kWh).
pub type Observation = (usize, usize, f64);

/// Coverage in plane-major order, with the number of feedback corrections.
pub struct Coverage {
    /// Fraction covered, by plane and row.
    pub planes: Vec<Vec<f64>>,
    /// Number of changes due to measured production.
    pub corrections: usize,
}

/// `_simulate_snow_coverage`. A correction after a slot affects the next row,
/// not the coverage already recorded for that slot.
pub fn simulate_snow_coverage(
    s: &Settings,
    snow: &Snow,
    temp: &[f64],
    planes: &[Plane],
    observations: &[Observation],
    installed: f64,
) -> Result<Coverage> {
    let rows = temp.len();
    bounds(rows, planes.len())?;
    if snow.fall.len() != rows
        || snow.depth.len() != rows
        || planes
            .iter()
            .any(|p| p.poa.len() != rows || p.tilt.len() != rows || p.clear.len() != rows)
    {
        return Err(DataError::value("Snow column length mismatch"));
    }
    let mut evidence = vec![None; rows];
    let mut work = 0_usize;
    for &(a, b, kwh) in observations {
        if a < b && b <= rows {
            work = work.saturating_add((b - a) * planes.len());
            if work > MAX_CELLS {
                return Err(DataError::value("Too many snow observations"));
            }
            evidence[b - 1] = Some((a, kwh));
        }
    }
    let hours = s.minutes as f64 / 60.0;
    let mut state = vec![0.0; planes.len()];
    let mut coverage = vec![vec![0.0; rows]; planes.len()];
    let mut corrections = 0;
    let mut damping_observed = 1.0;
    let mut damping_row = 0;
    let mut confirmed = false;
    let mut clear_run = 0;
    for row in 0..rows {
        let clear = snow.depth[row] < s.depth;
        clear_run = if clear { clear_run + 1 } else { 0 };
        if f64::from(clear_run) * hours > 2.0 * s.memory {
            confirmed = false;
        }
        if snow.fall[row] / hours > s.snowfall && snow.depth[row] >= s.depth {
            state.fill(1.0);
            damping_observed = 1.0;
            confirmed = false;
        } else if clear && !confirmed {
            state.fill(0.0);
        } else {
            let elapsed = (row - damping_row) as f64 * hours;
            let damping = 1.0 - (1.0 - damping_observed) * (-elapsed / s.memory).exp();
            for (p, value) in planes.iter().zip(&mut state) {
                if row > 0 && temp[row] > p.poa[row] / -80.0 {
                    let slide = 0.197 * sind(p.tilt[row]) * hours;
                    *value = np::clip(*value - slide * damping, 0.0, 1.0);
                }
            }
        }
        for (c, &value) in coverage.iter_mut().zip(&state) {
            c[row] = value;
        }
        let Some((first, kwh)) = evidence[row] else {
            continue;
        };
        let mut power = Vec::new();
        let mut obscured = Vec::new();
        for (p, c) in planes.iter().zip(&coverage) {
            let span = &p.clear[first..=row];
            power.extend_from_slice(span);
            obscured.extend(span.iter().zip(&c[first..=row]).map(|(a, b)| a * b));
        }
        let total = np::sum(&power);
        let clear_kwh = total * hours / 1000.0;
        if clear_kwh < s.fraction * installed / 1000.0 * ((row + 1 - first) as f64 * hours) {
            continue;
        }
        if total == 0.0 || clear_kwh == 0.0 {
            return Err(DataError::new(
                "ZeroDivisionError",
                "float division by zero",
            ));
        }
        let modelled = np::sum(&obscured) / total;
        let ratio = kwh / clear_kwh;
        let observed = np::clip(1.0 - ratio, 0.0, 1.0);
        if (observed - modelled).abs() >= 0.02 {
            let on_ground = snow.depth[first..=row].iter().any(|&v| v >= s.depth);
            if observed > modelled && !(modelled > 0.01 || (on_ground && ratio < s.detection)) {
                continue;
            }
            let target = modelled + s.gain * (observed - modelled);
            if target < modelled {
                for v in &mut state {
                    *v = np::clip(*v * (target / modelled), 0.0, 1.0);
                }
                damping_observed = 1.0;
            } else {
                for v in &mut state {
                    *v = np::clip(
                        1.0 - (1.0 - *v) * (1.0 - target) / (1.0 - modelled),
                        0.0,
                        1.0,
                    );
                }
                damping_observed *= 1.0 - s.gain;
                damping_row = row;
            }
            corrections += 1;
        }
        confirmed = observed >= 0.2;
        if confirmed {
            clear_run = 0;
        }
    }
    Ok(Coverage {
        planes: coverage,
        corrections,
    })
}

pub(crate) fn observations(
    consumer: &Consumer<'_>,
    frame: &Frame,
    period: Option<&Common>,
    peak: f64,
) -> Result<Vec<Observation>> {
    let s = consumer.settings;
    let Some(period) = period.filter(|_| s.feedback && !frame.times.is_empty()) else {
        return Ok(Vec::new());
    };
    let starts = frame.starts(s)?;
    let Some((grid, energy)) = samples(consumer, period, starts[0], true)? else {
        return Ok(Vec::new());
    };
    let ceiling = 1.1 * peak / 1000.0 * (grid.step as f64 / HOUR as f64);
    let mut result = Vec::new();
    for (i, kwh) in energy.into_iter().enumerate() {
        if !kwh.is_finite() || kwh < 0.0 || kwh > ceiling {
            continue;
        }
        let t = grid.start + i as i64 * grid.step;
        let first = starts.partition_point(|&v| v < t);
        let end = starts.partition_point(|&v| v < t + grid.step);
        if end - first == (grid.step / s.step()) as usize && !frame.lacks_irradiance(first..end) {
            result.push((first, end, kwh));
        }
    }
    Ok(result)
}

/// Sunshine lets the snow slide off below 0 °C as well. Assume the mean of the known days
/// at the same time of day where the irradiance is unknown, instead of darkness.
pub(crate) fn assume_usual_sun(frame: &Frame, planes: &mut [Plane]) {
    if !frame.unknown.contains(&true) {
        return;
    }
    let minute = |time: i64| (time - floor_div(time, 24 * HOUR) * 24 * HOUR) / MINUTE;
    for plane in planes {
        let mut known = BTreeMap::<i64, (Sum, f64)>::new();
        let rows = || frame.times.iter().zip(&frame.unknown);
        for ((&time, _), &poa) in rows()
            .zip(&plane.poa)
            .filter(|((_, unknown), _)| !**unknown)
        {
            let (sum, count) = known.entry(minute(time)).or_default();
            sum.add(poa);
            *count += 1.0;
        }
        for ((time, _), poa) in rows()
            .zip(&mut plane.poa)
            .filter(|((_, unknown), _)| **unknown)
        {
            let mean = known
                .get(&minute(*time))
                .map_or(0.0, |(sum, count)| sum.value / count);
            if mean > *poa {
                *poa = mean;
            }
        }
    }
}

/// Reduce the power by the coverage. `start` is the run start and `observed` the number of
/// measured intervals, for the log.
pub(crate) fn apply(
    frame: &mut Frame,
    planes: &[Plane],
    coverage: Coverage,
    start: i64,
    observed: usize,
) {
    let mut plant = Vec::with_capacity(frame.times.len());
    for (row, (dc, ac)) in frame.dc.iter_mut().zip(&mut frame.ac).enumerate() {
        let mut total = 0.0;
        let mut weighted = 0.0;
        let mut sum = 0.0;
        for (plane, c) in planes.iter().zip(&coverage.planes) {
            total += plane.clear[row];
            weighted += plane.clear[row] * c[row];
            sum += c[row];
        }
        let loss = if total > 0.0 {
            weighted / total
        } else {
            sum / planes.len() as f64
        };
        *dc *= 1.0 - loss;
        *ac *= 1.0 - loss;
        plant.push(loss);
    }
    if coverage.corrections > 0 || plant.iter().any(|&v| v > 0.0) {
        let row = frame.times.partition_point(|&t| t < start);
        eos_log::info!(
            MODULE,
            "PVForecastAkkudoktorLocal snow: coverage {:.0}% at run start, {} correction(s) from \
             {observed} measured interval(s).",
            plant[row.min(plant.len() - 1)] * 100.0,
            coverage.corrections
        );
    }
    frame.coverage = Some(plant);
}
