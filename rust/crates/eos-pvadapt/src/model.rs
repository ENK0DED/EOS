//! `prediction/pvakkuadaptmodel.py`: the small causal PV calibration model and the local
//! nowcast.
//!
//! `apply_nowcast` has no call site in EOS and is not ported.

use std::collections::BTreeMap;

use eos_numeric::{np, py};

use crate::error::{Error, Result};
use crate::numeric::{clip, clip_capacity, dot, exp2, interp, nansum, quantile};
use crate::series::{Series, aware_index, has_duplicates};
use crate::time::{HOUR, MINUTE, Stamp, Us, Zone, seconds};

/// One row of the training history of [`AdaptivePVModel::fit`]: the frame with the
/// columns `raw_power`, `measured_power` and `available_at`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrainingRow {
    /// The interval start (the index).
    pub time: Us,
    /// `raw_power` in W (NaN where missing).
    pub raw_power: f64,
    /// `measured_power` in W (NaN where missing).
    pub measured_power: f64,
    /// `available_at` (`None` for `NaT`).
    pub available_at: Option<Us>,
}

/// `AdaptivePVModel`: learns an energy bias and a smooth intraday shape from completed
/// measurements.
#[derive(Debug, Clone, PartialEq)]
pub struct AdaptivePVModel {
    /// `timezone`.
    pub timezone: String,
    /// `learning_days`.
    pub learning_days: i64,
    /// `min_days`.
    pub min_days: i64,
    /// `half_life_days`.
    pub half_life_days: f64,
    /// `shape_prior_kwh`.
    pub shape_prior_kwh: f64,
    /// `min_factor`.
    pub min_factor: f64,
    /// `max_factor`.
    pub max_factor: f64,
    /// `interval_minutes`.
    pub interval_minutes: i64,
    /// `allow_partial_days`.
    pub allow_partial_days: bool,
    /// `min_partial_day_samples`.
    pub min_partial_day_samples: i64,
    /// `outage_threshold`: days that deliver less than this part of the healthy ratio of
    /// measured to modelled energy are left out, 0 keeps all days.
    pub outage_threshold: f64,
    /// `gain`.
    pub gain: f64,
    /// `shape`.
    pub shape: Vec<f64>,
    /// `trained_days`.
    pub trained_days: i64,
}

impl Default for AdaptivePVModel {
    fn default() -> Self {
        Self {
            timezone: "Europe/Berlin".to_owned(),
            learning_days: 60,
            min_days: 4,
            half_life_days: 30.0,
            shape_prior_kwh: 2.0,
            min_factor: 0.2,
            max_factor: 3.0,
            interval_minutes: 15,
            allow_partial_days: false,
            min_partial_day_samples: 8,
            outage_threshold: 0.55,
            gain: 1.0,
            shape: vec![1.0; 12],
            trained_days: 0,
        }
    }
}

/// The sums of one local day of [`AdaptivePVModel::fit`].
#[derive(Debug, Clone, Copy, Default)]
struct DaySums {
    raw: f64,
    actual: f64,
    count: i64,
    daylight: i64,
}

impl AdaptivePVModel {
    /// `AdaptivePVModel(timezone=...)` with the other defaults.
    #[must_use]
    pub fn with_timezone(timezone: &str) -> Self {
        Self {
            timezone: timezone.to_owned(),
            ..Self::default()
        }
    }

    /// An outage of the plant or its sensor is no property of the plant. The upper quartile
    /// of the days stands for healthy.
    fn drop_outages(&self, days: &mut Vec<(Us, DaySums)>) {
        let most = days.iter().map(|(_, sums)| sums.raw).fold(0.0, f64::max);
        // A day with little energy is no evidence of an outage.
        let telling = |sums: &DaySums| sums.raw >= 0.2 * most;
        let ratios: Vec<f64> = days
            .iter()
            .filter(|(_, sums)| telling(sums))
            .map(|(_, sums)| sums.actual / sums.raw)
            .collect();
        let enough = i64::try_from(ratios.len()).is_ok_and(|days| days >= self.min_days);
        if self.outage_threshold > 0.0 && enough {
            let limit = self.outage_threshold * quantile(&ratios, 0.75);
            days.retain(|(_, sums)| !(telling(sums) && sums.actual / sums.raw < limit));
        }
    }

    /// `AdaptivePVModel.fit`: fits only completed previous local days available before
    /// `cutoff`.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the reference (interval, alignment, duplicates), the errors of
    /// the zone.
    pub fn fit(&mut self, history: &[TrainingRow], cutoff: Us) -> Result<()> {
        self.gain = 1.0;
        self.shape = vec![1.0; 12];
        self.trained_days = 0;
        if self.interval_minutes != 15 && self.interval_minutes != 60 {
            return Err(Error::value("Training intervals must be 15 or 60 minutes."));
        }
        if history.is_empty() {
            return Ok(());
        }
        let zone = Zone::new(&self.timezone)?;
        let mut history = history.to_vec();
        history.sort_by_key(|row| row.time);
        let index: Vec<Us> = history.iter().map(|row| row.time).collect();
        aware_index(&index, 15)?;
        let step = self.interval_minutes * MINUTE;
        if index
            .iter()
            .any(|&time| crate::time::floor(time, step) != time)
        {
            return Err(Error::value(
                "Training timestamps must align with their actual interval.",
            ));
        }
        if has_duplicates(&index) {
            return Err(Error::value("One training pair per interval is required."));
        }
        let today = zone.normalize(cutoff)?;
        let earliest = cutoff - self.learning_days.saturating_mul(crate::time::DAY);
        let mut pairs: Vec<(TrainingRow, Us)> = Vec::new();
        for row in &history {
            let day = zone.normalize(row.time)?;
            let valid = row
                .available_at
                .is_some_and(|available| available <= cutoff)
                && day < today
                && row.time >= earliest
                && row.raw_power.is_finite()
                && row.measured_power.is_finite()
                && row.raw_power >= 0.0
                && row.measured_power >= 0.0;
            if valid {
                pairs.push((*row, day));
            }
        }
        if pairs.is_empty() {
            return Ok(());
        }
        let mut days: BTreeMap<Us, DaySums> = BTreeMap::new();
        for (row, day) in &pairs {
            let sums = days.entry(*day).or_default();
            sums.raw += row.raw_power;
            sums.actual += row.measured_power;
            sums.count += 1;
            if row.raw_power > 50.0 {
                sums.daylight += 1;
            }
        }
        let mut kept: Vec<(Us, DaySums)> = Vec::new();
        for (&day, sums) in &days {
            let keep = if self.allow_partial_days {
                sums.daylight >= self.min_partial_day_samples && sums.raw > 200.0
            } else {
                let length = zone.add_days(day, 1)? - day;
                #[allow(clippy::cast_precision_loss)]
                let expected = seconds(length) / (self.interval_minutes * 60) as f64;
                #[allow(clippy::cast_precision_loss)]
                let complete = sums.count as f64 == expected;
                complete && sums.raw > 200.0
            };
            if keep {
                kept.push((day, *sums));
            }
        }
        self.drop_outages(&mut kept);
        self.trained_days = i64::try_from(kept.len()).unwrap_or(i64::MAX);
        if self.trained_days < self.min_days {
            return Ok(());
        }
        let ages: Vec<f64> = kept
            .iter()
            .map(|(day, _)| seconds(cutoff - day) / 86_400.0)
            .collect();
        let day_weights: Vec<f64> = ages
            .iter()
            .map(|age| exp2(-age / self.half_life_days))
            .collect();
        let actual: Vec<f64> = kept.iter().map(|(_, sums)| sums.actual).collect();
        let raw: Vec<f64> = kept.iter().map(|(_, sums)| sums.raw).collect();
        self.gain = clip(
            dot(&actual, &day_weights) / dot(&raw, &day_weights),
            self.min_factor,
            self.max_factor,
        );
        let kept_days: std::collections::HashSet<Us> = kept.iter().map(|(day, _)| *day).collect();
        let pairs: Vec<TrainingRow> = pairs
            .into_iter()
            .filter(|(_, day)| kept_days.contains(day))
            .map(|(row, _)| row)
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let interval = self.interval_minutes as f64;
        let hours: Vec<f64> = pairs
            .iter()
            .map(|row| local_hours(&zone, row.time, interval))
            .collect();
        let weights: Vec<f64> = pairs
            .iter()
            .map(|row| exp2(seconds(row.time - cutoff) / 86_400.0 / self.half_life_days))
            .collect();
        let raw_power: Vec<f64> = pairs.iter().map(|row| row.raw_power).collect();
        let measured: Vec<f64> = pairs.iter().map(|row| row.measured_power).collect();
        let prior_wh = self.shape_prior_kwh * 1000.0;
        for number in 0..12_usize {
            #[allow(clippy::cast_precision_loss)]
            let center = (number * 2 + 1) as f64;
            let kernel: Vec<f64> = hours
                .iter()
                .zip(&weights)
                .map(|(hour, weight)| {
                    let distance = (hour - center).abs();
                    let distance = np::minimum(distance, 24.0 - distance);
                    np::maximum(0.0, 1.0 - distance / 2.0) * weight
                })
                .collect();
            let raw_wh = dot(&kernel, &raw_power) * interval / 60.0;
            let actual_wh = dot(&kernel, &measured) * interval / 60.0;
            if let Some(entry) = self.shape.get_mut(number) {
                *entry = clip(
                    (actual_wh + prior_wh * self.gain) / (raw_wh + prior_wh),
                    self.min_factor,
                    self.max_factor,
                );
            }
        }
        Ok(())
    }

    /// `AdaptivePVModel.predict`: corrects the shape, conserving the learned energy per
    /// day.
    ///
    /// # Errors
    ///
    /// The `ValueError` of an index off the 15-minute boundaries, the errors of the zone,
    /// and a typed error for a shape that is not 12 values.
    pub fn predict(
        &self,
        raw_power: &Series,
        capacity_w: f64,
        resolution_minutes: i64,
    ) -> Result<Vec<f64>> {
        aware_index(&raw_power.index, 15)?;
        if self.shape.len() != 12 {
            return Err(Error::port("the shape of the model is not 12 values"));
        }
        let zone = Zone::new(&self.timezone)?;
        #[allow(clippy::cast_precision_loss)]
        let resolution = resolution_minutes as f64;
        let mut xp = Vec::with_capacity(14);
        let mut fp = Vec::with_capacity(14);
        xp.push(23.0 - 24.0);
        fp.push(self.shape[11]);
        for (number, value) in self.shape.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            xp.push((number * 2 + 1) as f64);
            fp.push(*value);
        }
        xp.push(1.0 + 24.0);
        fp.push(self.shape[0]);
        let mut scales: Vec<f64> = raw_power
            .index
            .iter()
            .map(|&time| interp(local_hours(&zone, time, resolution), &xp, &fp))
            .collect();
        let raw = &raw_power.values;
        let mut groups: Vec<(Us, Vec<usize>)> = Vec::new();
        let mut group_of: std::collections::HashMap<Us, usize> = std::collections::HashMap::new();
        for (position, &time) in raw_power.index.iter().enumerate() {
            let day = zone.normalize(time)?;
            let group = *group_of.entry(day).or_insert_with(|| {
                groups.push((day, Vec::new()));
                groups.len() - 1
            });
            if let Some((_, members)) = groups.get_mut(group) {
                members.push(position);
            }
        }
        for (_, members) in &groups {
            let before = nansum(members.iter().map(|&i| raw[i]));
            let after = nansum(members.iter().map(|&i| raw[i] * scales[i]));
            if before > 0.0 && after > 0.0 {
                let target = before * self.gain;
                let smallest = members
                    .iter()
                    .map(|&i| scales[i])
                    .fold(f64::INFINITY, np::minimum);
                let mut lo = 0.0;
                let mut hi = self.max_factor / py::max(smallest, 1e-12);
                for _ in 0..40 {
                    let multiplier = (lo + hi) / 2.0;
                    let energy = nansum(members.iter().map(|&i| {
                        raw[i] * clip(scales[i] * multiplier, self.min_factor, self.max_factor)
                    }));
                    if energy < target {
                        lo = multiplier;
                    } else {
                        hi = multiplier;
                    }
                }
                let multiplier = (lo + hi) / 2.0;
                for &i in members {
                    scales[i] = clip(scales[i] * multiplier, self.min_factor, self.max_factor);
                }
            }
        }
        Ok(raw
            .iter()
            .zip(&scales)
            .map(|(value, scale)| clip_capacity(value * scale, capacity_w))
            .collect())
    }
}

/// `local.hour + local.minute / 60 + interval / 120`.
fn local_hours(zone: &Zone, time: Us, interval: f64) -> f64 {
    let (hour, minute) = zone.hour_minute(time);
    #[allow(clippy::cast_precision_loss)]
    let value = hour as f64 + minute as f64 / 60.0 + interval / 120.0;
    value
}

/// One row of the reference history of [`apply_local_nowcast`] and
/// [`crate::trend::local_trend_features`]: the frame with the columns
/// `calibrated_power`, `clear_sky_power`, `measured_power`, `available_at` and
/// `eligible` that the provider builds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReferenceRow {
    /// The interval start (the index).
    pub time: Us,
    /// `calibrated_power` in W.
    pub calibrated_power: f64,
    /// `clear_sky_power` in W.
    pub clear_sky_power: f64,
    /// `measured_power` in W.
    pub measured_power: f64,
    /// `available_at` (`None` for `NaT`).
    pub available_at: Option<Us>,
    /// `eligible`.
    pub eligible: bool,
}

/// The parameters of [`apply_local_nowcast`] after its required arguments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NowcastOptions {
    /// `half_life_minutes`.
    pub half_life_minutes: f64,
    /// `horizon_minutes`.
    pub horizon_minutes: i64,
    /// `max_age_minutes`.
    pub max_age_minutes: i64,
    /// `capacity_w`.
    pub capacity_w: f64,
    /// `reference_interval_minutes`.
    pub reference_interval_minutes: i64,
}

impl Default for NowcastOptions {
    fn default() -> Self {
        Self {
            half_life_minutes: 30.0,
            horizon_minutes: 120,
            max_age_minutes: 30,
            capacity_w: 0.0,
            reference_interval_minutes: 15,
        }
    }
}

/// `pvakkuadaptmodel.py:apply_local_nowcast`: carries a recent local weather residual
/// toward the current weather forecast.
///
/// # Errors
///
/// The `ValueError`s of the reference (alignment, interval, decay and horizon,
/// duplicates, a clear sky series with a time stamp twice).
pub fn apply_local_nowcast(
    prediction: &Series,
    clear_sky_power: &Series,
    history: &[ReferenceRow],
    cutoff: &Stamp,
    options: &NowcastOptions,
) -> Result<Vec<f64>> {
    aware_index(&prediction.index, 15)?;
    let interval_minutes = options.reference_interval_minutes;
    if interval_minutes != 5 && interval_minutes != 15 {
        return Err(Error::value(
            "Local reference intervals must be 5 or 15 minutes.",
        ));
    }
    let history_index: Vec<Us> = history.iter().map(|row| row.time).collect();
    aware_index(&history_index, interval_minutes)?;
    if options.half_life_minutes <= 0.0 || options.horizon_minutes <= 0 {
        return Err(Error::value(
            "Local nowcast decay and horizon must be positive.",
        ));
    }
    if has_duplicates(&history_index) {
        return Err(Error::value(
            "One reference measurement per interval is required.",
        ));
    }
    let unchanged = || prediction.values.clone();
    if history.is_empty() {
        return Ok(unchanged());
    }
    let interval = interval_minutes * MINUTE;
    let cut = cutoff.us;
    let mut recent: Vec<ReferenceRow> = history
        .iter()
        .filter(|row| {
            row.available_at.is_some_and(|available| available <= cut)
                && row.time + interval <= cut
                && row.time >= cut - HOUR
        })
        .copied()
        .collect();
    recent.sort_by_key(|row| row.time);
    let recent = &recent[recent.len().saturating_sub(2)..];
    let [first, last] = recent else {
        return Ok(unchanged());
    };
    if last.time - first.time != interval {
        return Ok(unchanged());
    }
    let end = last.time + interval;
    if cut - end > options.max_age_minutes * MINUTE {
        return Ok(unchanged());
    }
    if recent.iter().any(|row| {
        !row.calibrated_power.is_finite()
            || !row.measured_power.is_finite()
            || !row.clear_sky_power.is_finite()
    }) {
        return Ok(unchanged());
    }
    if recent
        .iter()
        .any(|row| row.measured_power < 0.0 || row.clear_sky_power < 150.0)
    {
        return Ok(unchanged());
    }
    if !recent.iter().all(|row| row.eligible) {
        return Ok(unchanged());
    }
    let residual: Vec<f64> = recent
        .iter()
        .map(|row| {
            clip(
                (row.measured_power - row.calibrated_power) / row.clear_sky_power,
                -1.5,
                1.5,
            )
        })
        .collect();
    let local_error = dot(&residual, &[0.35, 0.65]);
    let age = seconds(cut - (last.time + interval / 2)) / 60.0;
    let envelope = clear_sky_power.reindex(&prediction.index)?;
    #[allow(clippy::cast_precision_loss)]
    let horizon = options.horizon_minutes as f64;
    let today = cutoff.date();
    Ok(prediction
        .index
        .iter()
        .zip(&prediction.values)
        .zip(&envelope)
        .map(|((&time, &value), &sky)| {
            let lead = seconds(time - cut) / 60.0;
            let decay = exp2(-np::maximum(0.0, lead + age) / options.half_life_minutes);
            let taper = clip(2.0 * (1.0 - lead / horizon), 0.0, 1.0);
            let same_day = cutoff.zone.date(time) == today;
            let usable = lead >= 0.0 && lead < horizon && same_day;
            let factor = if usable {
                local_error * decay * taper
            } else {
                0.0
            };
            let result = if sky.is_nan() {
                value
            } else {
                value + sky * factor
            };
            clip_capacity(result, options.capacity_w)
        })
        .collect())
}
