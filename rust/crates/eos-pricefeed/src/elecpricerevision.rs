//! `prediction/elecpricerevision.py`: D+2 to D+5 hourly correction in ct/kWh.
use crate::{DataError, Result, service::date};
use eos_data::timestamp::{datetime_in, instant_us};
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::Input,
    timedelta::Num,
};
use serde_json::Value;
use std::collections::BTreeMap;

/// Cache identity from elecpriceresidualloadcore.py.
pub const BASIS_VERSION: &str = "pv_nonnegative_u3_tail_load_error_normal_anchor_v3";
/// Market zone.
pub const ZONE: &str = "Europe/Berlin";
/// The component order in the revision block.
pub const COMPONENTS: [&str; 6] = [
    "point",
    "rl_gw",
    "load_gw",
    "wind_on_gw",
    "wind_off_gw",
    "pv_gw",
];
/// Coefficient order of the fitted models. The half model takes the first 27.
pub const FEATURES: [&str; 37] = [
    "rhat_gw_lag1",
    "rhat_gw_lead1",
    "rhat_gw_lag3",
    "rhat_gw_lead3",
    "renewable_gw_lag1",
    "renewable_gw_lead1",
    "renewable_gw_lag3",
    "renewable_gw_lead3",
    "pv_gw_lag1",
    "pv_gw_lead1",
    "pv_gw_lag3",
    "pv_gw_lead3",
    "wind_on_gw_lag1",
    "wind_on_gw_lead1",
    "wind_on_gw_lag3",
    "wind_on_gw_lead3",
    "point_lag1",
    "point_lead1",
    "point_lag3",
    "point_lead3",
    "price_curve_ramp_up",
    "price_curve_ramp_down",
    "d1_error_shape",
    "d1_price_shape",
    "known_shape_adjacent",
    "is_weekend_diff",
    "shape_regime",
    "point_revision",
    "rhat_gw_revision",
    "load_gw_revision",
    "wind_on_gw_revision",
    "wind_off_gw_revision",
    "pv_gw_revision",
    "anchor_revision",
    "curve_revision",
    "point_revision_daily_mean",
    "rhat_gw_revision_daily_mean",
];

/// Damping factor of each target day.
pub fn damping(horizon: i64) -> f64 {
    match horizon {
        2 => 0.8,
        3 => 0.6,
        4 => 0.5,
        5 => 0.4,
        _ => f64::NAN,
    }
}

/// One row of the raw revision frame.
#[derive(Clone, Debug)]
pub struct Row {
    /// UTC microseconds.
    pub stamp: i64,
    /// Point price, residual, load, onshore wind, offshore wind and PV.
    pub components: [f64; 6],
    /// Local days from issue.
    pub horizon: i64,
    /// Undamped price anchor.
    pub anchor: f64,
    /// Price response to adding 10 GW.
    pub up: f64,
    /// Price response to removing 10 GW.
    pub down: f64,
}

/// A published market hour and the corresponding price on the curve.
#[derive(Clone, Copy)]
pub struct Published {
    /// UTC microseconds.
    pub stamp: i64,
    /// Day-ahead price.
    pub actual: f64,
    /// Price on the residual-load curve.
    pub curve: f64,
}

pub(crate) fn shift(day: &DateTime, days: i64) -> Result<DateTime> {
    Ok(day.add(&Units {
        days: Num::Int(days),
        ..Units::default()
    })?)
}

pub(crate) fn market_day(day: &str) -> Result<DateTime> {
    if day.len() > 128 || day.trim().is_empty() {
        return Err(DataError::value("invalid market day"));
    }
    // Preserve the written date even when the offset would cross midnight in Berlin.
    let text = day.trim().split(['T', 't', ' ']).next().unwrap_or("");
    let iso = if text.len() == 8 && text.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &text[..4], &text[4..6], &text[6..])
    } else if let [month, day, year] = text.split('/').collect::<Vec<_>>().as_slice()
        && year.len() == 4
    {
        format!("{year}-{month}-{day}")
    } else {
        text.replace('/', "-")
    };
    Ok(date(Input::Str(iso), ZONE)?.start_of("day")?)
}

pub(crate) fn grid(day: &DateTime) -> Result<Vec<i64>> {
    let start = instant_us(day)?;
    let end = instant_us(&shift(day, 1)?)?;
    Ok((start..end).step_by(3_600_000_000).collect())
}

/// `hours`: UTC instants (microseconds) of the written local market date.
pub fn hours(day: &str) -> Result<Vec<i64>> {
    grid(&market_day(day)?)
}

pub(crate) fn monday(day: &DateTime) -> Result<String> {
    Ok(shift(day, -i64::from(day.day_of_week()))?.to_date_string()?)
}

fn ramp_values(row: &Row) -> [f64; 5] {
    let [point, resid, _, on, off, pv] = row.components;
    [resid, on + off + pv, pv, on, point]
}

/// `feature_frame` in coefficient order. Invalid grids have no frame. A missing
/// spring hour or unmatched previous revision stays NaN and excludes just those fits.
pub fn feature_frame(
    frame: &[Row],
    d1: &[Published],
    previous: Option<&[Row]>,
    issue: &str,
) -> Result<Option<Vec<[f64; 37]>>> {
    let day = market_day(issue)?;
    let tomorrow = shift(&day, 1)?;
    if !d1.iter().map(|p| p.stamp).eq(grid(&tomorrow)?)
        || d1
            .iter()
            .any(|p| !p.actual.is_finite() || !p.curve.is_finite())
    {
        return Ok(None);
    }
    let mut targets = Vec::new();
    for h in 2..=5 {
        targets.extend(grid(&shift(&day, h)?)?.into_iter().map(|t| (t, h)));
    }
    if !frame.iter().map(|r| (r.stamp, r.horizon)).eq(targets) {
        return Ok(None);
    }
    let mut old = BTreeMap::new();
    if let Some(rows) = previous {
        if rows.len() > 256 {
            return Err(DataError::not_supported("revision frame too long"));
        }
        for row in rows {
            if old.insert(row.stamp, row).is_some() {
                old.clear();
                break;
            }
        }
    }
    let mean_price = eos_numeric::np::mean(&d1.iter().map(|p| p.actual).collect::<Vec<_>>());
    let mean_error =
        eos_numeric::np::mean(&d1.iter().map(|p| p.actual - p.curve).collect::<Vec<_>>());
    let mut profile = [[0.0; 3]; 24];
    for point in d1 {
        let hour = datetime_in(point.stamp, ZONE)?.n.hour as usize;
        let slot = &mut profile[hour];
        slot[0] += point.actual - point.curve - mean_error;
        slot[1] += point.actual - mean_price;
        slot[2] += 1.0;
    }
    for [error, price, count] in &mut profile {
        *error /= *count;
        *price /= *count;
    }
    let mut features = Vec::with_capacity(frame.len());
    for (i, row) in frame.iter().enumerate() {
        let mut f = [f64::NAN; 37];
        let local = datetime_in(row.stamp, ZONE)?;
        let h = local.n.hour as usize;
        let [err, price, _] = profile[h];
        let weekend = f64::from((local.day_of_week() >= 5) != (tomorrow.day_of_week() >= 5));
        f[22..27].copy_from_slice(&[
            err,
            price,
            profile[(h + 1) % 24][0] - profile[(h + 23) % 24][0],
            weekend,
            err * weekend,
        ]);
        for (k, current) in ramp_values(row).into_iter().enumerate() {
            for (s, step) in [1, 3].into_iter().enumerate() {
                let lag = i
                    .checked_sub(step)
                    .and_then(|j| frame.get(j))
                    .map_or(0.0, |r| current - ramp_values(r)[k]);
                let lead = frame
                    .get(i + step)
                    .map_or(0.0, |r| ramp_values(r)[k] - current);
                let col = k * 4 + s * 2;
                f[col] = if lag.is_nan() { 0.0 } else { lag / step as f64 };
                f[col + 1] = if lead.is_nan() {
                    0.0
                } else {
                    lead / step as f64
                };
            }
        }
        f[20] = f[1] * row.up;
        f[21] = f[0] * row.down;
        if let Some(prev) = old.get(&row.stamp)
            && prev.horizon == row.horizon + 1
        {
            for ((out, a), b) in f[27..33]
                .iter_mut()
                .zip(row.components)
                .zip(prev.components)
            {
                *out = a - b;
            }
            f[33] = damping(row.horizon) * row.anchor - damping(prev.horizon) * prev.anchor;
            f[34] = f[27] - f[33];
        }
        features.push(f);
    }
    for h in 2..=5 {
        for k in 0..2 {
            let mut sum = 0.0;
            let mut correction = 0.0;
            let mut count = 0.0;
            for (row, f) in frame.iter().zip(&features) {
                if row.horizon == h && !f[27 + k].is_nan() {
                    let delta = f[27 + k] - correction;
                    let next = sum + delta;
                    correction = (next - sum) - delta;
                    sum = next;
                    count += 1.0;
                }
            }
            for (row, f) in frame.iter().zip(&mut features) {
                if row.horizon == h {
                    f[35 + k] = sum / count;
                }
            }
        }
    }
    Ok(Some(features))
}

/// Apply the week's half fit first, then overwrite eligible hours with the full fit.
pub fn apply_revision(
    frame: &[Row],
    d1: &[Published],
    previous: Option<&[Row]>,
    weights: &Value,
    issue: &str,
) -> Result<Vec<f64>> {
    if frame.len() > 128 {
        return Err(DataError::not_supported("revision frame too long"));
    }
    let mut output: Vec<_> = frame.iter().map(|r| r.components[0]).collect();
    if weights["week"] != monday(&market_day(issue)?)? {
        return Ok(output);
    }
    let Some(features) = feature_frame(frame, d1, previous, issue)? else {
        return Ok(output);
    };
    let invalid = || DataError::value("invalid weekly model");
    let models = weights["models"].as_object().ok_or_else(invalid)?;
    for h in 2..=5 {
        let Some(model) = models.get(&h.to_string()) else {
            continue;
        };
        if !model.is_object() {
            return Err(invalid());
        }
        for (key, n) in [("half", 27), ("revision", 37)] {
            let fit = &model[key];
            if fit.is_null() {
                continue;
            }
            let intercept = fit["intercept"]
                .as_f64()
                .or_else(|| fit["intercept"].as_str()?.parse().ok())
                .ok_or_else(invalid)?;
            let coef = fit["coef"]
                .as_array()
                .filter(|v| v.len() == n)
                .ok_or_else(invalid)?
                .iter()
                .map(|x| x.as_f64().ok_or_else(invalid))
                .collect::<Result<Vec<_>>>()?;
            for ((row, f), out) in frame.iter().zip(&features).zip(&mut output) {
                if row.horizon == h && f[..n].iter().all(|v| v.is_finite()) {
                    let dot = f[..n].iter().zip(&coef).map(|(x, b)| x * b).sum::<f64>();
                    *out = row.components[0] + 0.5 * (intercept + dot);
                }
            }
        }
    }
    Ok(output)
}
