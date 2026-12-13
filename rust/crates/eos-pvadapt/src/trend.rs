//! `prediction/pvakkuadapttrend.py`: causal, lead-specific learning of local PV residual
//! persistence and trends.

use std::collections::{BTreeMap, BTreeSet};

use eos_numeric::{np, py};

use crate::error::{Error, Result};
use crate::model::ReferenceRow;
use crate::numeric::{Matrix, clip, clip_capacity, dot, exp2, solve, std};
use crate::series::{Series, aware_index, has_duplicates};
use crate::time::{DAY, HOUR, MINUTE, Stamp, Us, Zone, seconds};

/// `LEVEL_FEATURES`.
pub const LEVEL_FEATURES: [&str; 4] = ["prior_residual", "level", "weather_change", "intercept"];
/// `TREND_FEATURES`.
pub const TREND_FEATURES: [&str; 4] = ["ramp", "slope", "volatility", "consistent_ramp"];
/// `FEATURES`: the level features, then the trend features.
pub const FEATURES: [&str; 8] = [
    "prior_residual",
    "level",
    "weather_change",
    "intercept",
    "ramp",
    "slope",
    "volatility",
    "consistent_ramp",
];

/// One row of the frame of [`local_trend_features`]: the eight features (NaN where
/// disabled) and `feature_available_at`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FeatureRow {
    /// The features in the order of [`FEATURES`].
    pub values: [f64; 8],
    /// `feature_available_at` (`None` for `NaT`).
    pub available_at: Option<Us>,
}

impl FeatureRow {
    /// A row of NaN features without availability.
    #[must_use]
    pub fn missing() -> Self {
        Self {
            values: [f64::NAN; 8],
            available_at: None,
        }
    }
}

/// The frame of [`local_trend_features`]: one row per future time stamp.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Features {
    /// The future time stamps.
    pub index: Vec<Us>,
    /// The rows.
    pub rows: Vec<FeatureRow>,
}

impl Features {
    /// `features.reindex(index)`: the row at each time stamp, missing where none.
    #[must_use]
    pub fn reindex(&self, index: &[Us]) -> Vec<FeatureRow> {
        let lookup: std::collections::HashMap<Us, usize> = self
            .index
            .iter()
            .enumerate()
            .map(|(position, &time)| (time, position))
            .collect();
        index
            .iter()
            .map(|time| {
                lookup
                    .get(time)
                    .and_then(|&position| self.rows.get(position).copied())
                    .unwrap_or_else(FeatureRow::missing)
            })
            .collect()
    }
}

/// `pvakkuadapttrend.py:local_trend_features`: describes four complete past intervals
/// without reading future actuals.
///
/// # Errors
///
/// The `ValueError`s of the reference (alignment, resolution, duplicates), and that of a
/// reference sky series with a time stamp twice.
pub fn local_trend_features(
    history: &[ReferenceRow],
    future_reference: &Series,
    future_reference_sky: &Series,
    cutoff: &Stamp,
    reference_interval_minutes: i64,
) -> Result<Features> {
    let future_index = future_reference.index.clone();
    aware_index(&future_index, 15)?;
    if reference_interval_minutes != 5 && reference_interval_minutes != 15 {
        return Err(Error::value(
            "Reference resolution must be 5 or 15 minutes.",
        ));
    }
    let history_index: Vec<Us> = history.iter().map(|row| row.time).collect();
    aware_index(&history_index, reference_interval_minutes)?;
    if has_duplicates(&history_index) || has_duplicates(&future_index) {
        return Err(Error::value(
            "Distinct reference and forecast timestamps required.",
        ));
    }
    let mut result = Features {
        index: future_index.clone(),
        rows: vec![FeatureRow::missing(); future_index.len()],
    };
    if history.is_empty() {
        return Ok(result);
    }
    let cut = cutoff.us;
    let interval = reference_interval_minutes * MINUTE;
    let mut recent: Vec<ReferenceRow> = history
        .iter()
        .filter(|row| {
            row.available_at.is_some_and(|available| available <= cut)
                && row.time + interval <= cut
                && row.time >= cut - 2 * HOUR
        })
        .copied()
        .collect();
    recent.sort_by_key(|row| row.time);
    let recent = &recent[recent.len().saturating_sub(4)..];
    let [_, _, _, last] = recent else {
        return Ok(result);
    };
    if recent
        .windows(2)
        .any(|pair| pair[1].time - pair[0].time != interval)
    {
        return Ok(result);
    }
    if cut - (last.time + interval) > 30 * MINUTE {
        return Ok(result);
    }
    if recent.iter().any(|row| {
        !row.calibrated_power.is_finite()
            || !row.measured_power.is_finite()
            || !row.clear_sky_power.is_finite()
    }) {
        return Ok(result);
    }
    if recent
        .iter()
        .any(|row| row.calibrated_power < 0.0 || row.measured_power < 0.0)
    {
        return Ok(result);
    }
    if recent.iter().any(|row| row.clear_sky_power < 150.0) {
        return Ok(result);
    }
    if !recent.iter().all(|row| row.eligible) {
        return Ok(result);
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
    let level = dot(&residual[2..], &[0.35, 0.65]);
    #[allow(clippy::cast_precision_loss)]
    let minutes = reference_interval_minutes as f64;
    let changes: Vec<f64> = residual
        .windows(2)
        .map(|pair| (pair[1] - pair[0]) * 15.0 / minutes)
        .collect();
    let ramp = changes[2];
    let slope = dot(&residual, &[-0.3, -0.1, 0.1, 0.3]) * 15.0 / minutes;
    let volatility = std(&changes, 0);
    let consistent = if sign(changes[2]) == sign(changes[1]) {
        ramp
    } else {
        0.0
    };
    let current_weather = last.calibrated_power / last.clear_sky_power;
    let sky = future_reference_sky.reindex(&future_index)?;
    let age = seconds(cut - (last.time + interval / 2)) / 60.0;
    let available = recent.iter().filter_map(|row| row.available_at).max();
    let today = cutoff.date();
    for (position, &time) in future_index.iter().enumerate() {
        let lead = seconds(time - cut) / 60.0;
        let decay = exp2(-np::maximum(0.0, lead + age) / 30.0);
        let taper = clip(2.0 * (1.0 - lead / 120.0), 0.0, 1.0);
        let reference = future_reference.values[position];
        let reference_sky = sky[position];
        let valid = (0.0..120.0).contains(&lead)
            && cutoff.zone.date(time) == today
            && reference_sky >= 150.0
            && reference.is_finite()
            && reference >= 0.0;
        if valid {
            result.rows[position] = FeatureRow {
                values: [
                    level * decay * taper,
                    level,
                    clip(current_weather - reference / reference_sky, -1.5, 1.5),
                    1.0,
                    ramp,
                    slope,
                    volatility,
                    consistent,
                ],
                available_at: available,
            };
        }
    }
    Ok(result)
}

/// `np.sign` of a finite float.
fn sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// One archived sample of [`LocalPVTrendModel::fit`]: a row of the frame
/// `PVLearningStore.training` returns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrendSample {
    /// The features in the order of [`FEATURES`] (NaN where missing).
    pub features: [f64; 8],
    /// `feature_available_at` (`None` for `NaT`).
    pub feature_available_at: Option<Us>,
    /// `issue`.
    pub issue: Us,
    /// `time`: the target.
    pub time: Us,
    /// `lead_minutes`.
    pub lead_minutes: f64,
    /// `target_available_at`.
    pub target_available_at: Option<Us>,
    /// `target_residual`.
    pub target_residual: f64,
    /// `reference_sky_w`.
    pub reference_sky_w: f64,
}

/// `LocalPVTrendModel`: a robust correction per forecast lead, shrinking to the old
/// nowcast.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalPVTrendModel {
    /// `use_trend`.
    pub use_trend: bool,
    /// `timezone`.
    pub timezone: String,
    /// `learning_days`.
    pub learning_days: i64,
    /// `half_life_days`.
    pub half_life_days: f64,
    /// `min_days`.
    pub min_days: i64,
    /// `min_samples`.
    pub min_samples: i64,
    /// `ridge`.
    pub ridge: f64,
    /// `scale_features`.
    pub scale_features: bool,
    /// `coefficients`: per lead bucket, in the order of the buckets.
    pub coefficients: BTreeMap<i64, Vec<f64>>,
    /// `training_counts`.
    pub training_counts: BTreeMap<i64, i64>,
}

impl Default for LocalPVTrendModel {
    fn default() -> Self {
        Self {
            use_trend: true,
            timezone: "Europe/Berlin".to_owned(),
            learning_days: 21,
            half_life_days: 14.0,
            min_days: 5,
            min_samples: 100,
            ridge: 20.0,
            scale_features: false,
            coefficients: BTreeMap::new(),
            training_counts: BTreeMap::new(),
        }
    }
}

impl LocalPVTrendModel {
    /// `feature_names`: the number of features the model uses (of [`FEATURES`]).
    #[must_use]
    pub fn feature_count(&self) -> usize {
        if self.use_trend { 8 } else { 4 }
    }

    /// `feature_names`.
    #[must_use]
    pub fn feature_names(&self) -> &'static [&'static str] {
        &FEATURES[..self.feature_count()]
    }

    /// `LocalPVTrendModel.fit`: fits with available labels from previous days, with
    /// recency and Huber weights.
    ///
    /// # Errors
    ///
    /// The `ValueError` of a non-positive ridge or half-life, the errors of the zone and
    /// of the linear solve.
    pub fn fit(&mut self, samples: &[TrendSample], cutoff: Us) -> Result<()> {
        self.coefficients.clear();
        self.training_counts.clear();
        if self.ridge <= 0.0 || self.half_life_days <= 0.0 {
            return Err(Error::value(
                "Positive regularization and recency half-life required.",
            ));
        }
        if samples.is_empty() {
            return Ok(());
        }
        let zone = Zone::new(&self.timezone)?;
        let today = zone.normalize(cutoff)?;
        let count = self.feature_count();
        let earliest = cutoff - self.learning_days.saturating_mul(DAY);
        let mut buckets: BTreeMap<i64, Vec<&TrendSample>> = BTreeMap::new();
        for sample in samples {
            let valid = sample.issue < sample.time
                && sample
                    .feature_available_at
                    .is_some_and(|available| available <= sample.issue)
                && sample
                    .target_available_at
                    .is_some_and(|available| available >= sample.time + 15 * MINUTE)
                && sample
                    .target_available_at
                    .is_some_and(|available| available <= cutoff)
                && zone.normalize(sample.time)? < today
                && sample.issue >= earliest
                && sample.features[..count]
                    .iter()
                    .all(|value| value.is_finite())
                && sample.target_residual.is_finite()
                && sample.reference_sky_w.is_finite()
                && sample.reference_sky_w >= 150.0
                && sample.lead_minutes >= 0.0
                && sample.lead_minutes < 120.0;
            if valid {
                #[allow(clippy::cast_possible_truncation)]
                let bucket = (sample.lead_minutes / 15.0).ceil() as i64 * 15;
                buckets.entry(bucket).or_default().push(sample);
            }
        }
        let mut prior = vec![0.0; count];
        prior[0] = 1.0;
        for (bucket, part) in buckets {
            let days: BTreeSet<_> = part.iter().map(|sample| zone.date(sample.time)).collect();
            let size = i64::try_from(part.len()).unwrap_or(i64::MAX);
            self.training_counts.insert(bucket, size);
            if size < self.min_samples
                || i64::try_from(days.len()).unwrap_or(i64::MAX) < self.min_days
            {
                continue;
            }
            let x: Vec<&[f64]> = part
                .iter()
                .map(|sample| &sample.features[..count])
                .collect();
            let y: Vec<f64> = part
                .iter()
                .map(|sample| clip(sample.target_residual, -1.5, 1.5))
                .collect();
            let base: Vec<f64> = part
                .iter()
                .map(|sample| {
                    let age = seconds(cutoff - sample.issue) / 86_400.0;
                    exp2(-age / self.half_life_days) * py::min(1.0, sample.reference_sky_w / 1500.0)
                })
                .collect();
            let mut weight = base.clone();
            let mut scale = vec![1.0; count];
            if self.scale_features {
                let total: f64 = base.iter().sum();
                for (column, entry) in scale.iter_mut().enumerate() {
                    let weighted: f64 = x
                        .iter()
                        .zip(&base)
                        .map(|(row, w)| row[column] * row[column] * w)
                        .sum();
                    *entry = np::maximum((weighted / total).sqrt(), 1e-3);
                }
            }
            let penalty: Vec<f64> = scale.iter().map(|s| s * s * self.ridge).collect();
            let mut coef = prior.clone();
            for _ in 0..4 {
                let mut matrix = Matrix::zeros(count);
                let mut rhs = vec![0.0; count];
                for ((row, w), target) in x.iter().zip(&weight).zip(&y) {
                    for i in 0..count {
                        for j in 0..count {
                            matrix.add(i, j, row[i] * w * row[j]);
                        }
                        rhs[i] += row[i] * (w * target);
                    }
                }
                for i in 0..count {
                    matrix.add(i, i, penalty[i]);
                    rhs[i] += penalty[i] * prior[i];
                }
                coef = solve(&matrix, &rhs)?;
                weight = x
                    .iter()
                    .zip(&y)
                    .zip(&base)
                    .map(|((row, target), b)| {
                        let error = (target - dot(row, &coef)).abs();
                        b * np::minimum(1.0, 0.15 / np::maximum(error, 1e-9))
                    })
                    .collect();
            }
            self.coefficients.insert(bucket, coef);
        }
        Ok(())
    }

    /// `LocalPVTrendModel.predict`: transfers learned reference residuals to the plant;
    /// otherwise keeps the fallback.
    ///
    /// # Errors
    ///
    /// The `ValueError` of an index off the 15-minute boundaries, a series with a time
    /// stamp twice, and a typed error for coefficients of another length than the
    /// features.
    pub fn predict(
        &self,
        prediction: &Series,
        clear_sky_power: &Series,
        features: &Features,
        cutoff: &Stamp,
        fallback: &Series,
        capacity_w: f64,
    ) -> Result<Vec<f64>> {
        aware_index(&prediction.index, 15)?;
        let index = &prediction.index;
        let mut result = fallback.reindex(index)?;
        let rows = features.reindex(index);
        let sky = clear_sky_power.reindex(index)?;
        let count = self.feature_count();
        let today = cutoff.date();
        for (position, &time) in index.iter().enumerate() {
            let lead = seconds(time - cutoff.us) / 60.0;
            #[allow(clippy::cast_possible_truncation)]
            let bucket = (lead / 15.0).ceil() as i64 * 15;
            let row = &rows[position];
            let valid = (0.0..120.0).contains(&lead)
                && cutoff.zone.date(time) == today
                && row.values[..count].iter().all(|value| value.is_finite())
                && row
                    .available_at
                    .is_some_and(|available| available <= cutoff.us)
                && sky[position].is_finite()
                && prediction.values[position].is_finite();
            if !valid {
                continue;
            }
            let Some(coef) = self.coefficients.get(&bucket) else {
                continue;
            };
            if coef.len() != count {
                return Err(Error::port("trend coefficients of another length"));
            }
            let residual = clip(dot(&row.values[..count], coef), -1.5, 1.5);
            let taper = clip((120.0 - lead) / 30.0, 0.0, 1.0);
            result[position] =
                prediction.values[position] + np::maximum(sky[position], 0.0) * residual * taper;
        }
        Ok(result
            .into_iter()
            .map(|value| clip_capacity(value, capacity_w))
            .collect())
    }
}
