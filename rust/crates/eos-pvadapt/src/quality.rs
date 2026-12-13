//! Causal selection of short-term corrections (prediction/pvakkuadaptquality.py).

use crate::error::Result;
use crate::time::{Stamp, Us, milliseconds};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// One measured interval for one channel. Missing power is NaN.
#[derive(Clone, Copy, Debug)]
pub struct Reading {
    /// Mean power in watts.
    pub power: f64,
    /// Receipt of the last required sample or guard.
    pub available: Option<Us>,
    /// Independent of curtailment.
    pub eligible: bool,
}

/// An observation row in the provider's quarter-hour frame.
#[derive(Debug, Default)]
pub struct Observation {
    /// Measurements by key.
    pub readings: BTreeMap<String, Reading>,
    /// Whole-plant power.
    pub actual: Option<f64>,
    /// Independent reference power.
    pub reference: Option<f64>,
    /// Latest receipt of the reference channels.
    pub available: Option<Us>,
}

/// Distinct, aware observation intervals in UTC.
pub type Observations = BTreeMap<Us, Observation>;
/// Physical or learning keys in each correction group.
pub type Groups = BTreeMap<String, Vec<String>>;

impl Observation {
    /// Sum only if all channels are independently eligible and available.
    pub fn truth(&self, keys: &[String], cutoff: Us) -> Option<f64> {
        keys.iter().try_fold(0., |sum, key| {
            let r = self.readings.get(key)?;
            (r.eligible && !r.power.is_nan() && r.available? <= cutoff).then_some(sum + r.power)
        })
    }
}

/// Evidence thresholds shared with long-range selection.
#[derive(Clone, Copy, Debug)]
pub struct Validation {
    /// Local days in the validation window.
    pub window: i64,
    /// Minimum distinct days.
    pub days: usize,
    /// Minimum paired intervals.
    pub samples: usize,
    /// Required fractional improvement.
    pub improvement: f64,
    /// Availability of the second and third candidates.
    pub enabled: [bool; 2],
}

impl Default for Validation {
    fn default() -> Self {
        Self {
            window: 7,
            days: 3,
            samples: 32,
            improvement: 0.02,
            enabled: [true, true],
        }
    }
}

pub(crate) fn stage(lead: f64) -> i64 {
    ((lead / 15.).ceil() as i64).saturating_mul(15)
}

/// Select frozen group candidates with equal weight per local day.
pub fn select_corrections(
    rows: &[Value],
    observed: &Observations,
    groups: &Groups,
    issue: &Stamp,
    reference_group: Option<&str>,
    validation: Validation,
) -> Result<Value> {
    let end = issue.zone.normalize(issue.us)?;
    let start = issue.zone.add_days(end, -validation.window)?;
    let mut selected = json!({});
    for (group, keys) in groups {
        let truth: BTreeMap<_, _> = observed
            .range(start..end)
            .filter_map(|(&time, r)| {
                Some((
                    milliseconds(time),
                    (r.truth(keys, issue.us)?, issue.zone.date(time)),
                ))
            })
            .collect();
        let mut votes = BTreeMap::new();
        for row in rows {
            let (Some(target), Some(issued), Some(lead)) = (
                row["target_ms"].as_i64(),
                row["issue_ms"].as_i64(),
                row["lead_minutes"].as_f64(),
            ) else {
                continue;
            };
            let Some(&(actual, day)) = truth.get(&target) else {
                continue;
            };
            if issued >= target || !(0.0..120.).contains(&lead) {
                continue;
            }
            let candidate = &row["groups"][group];
            let values = if candidate.is_null() && reference_group == Some(group) {
                [
                    "reference_calibrated_w",
                    "reference_local_w",
                    "reference_adaptive_w",
                ]
                .map(|k| row[k].as_f64())
            } else {
                ["calibrated", "local", "trend"].map(|k| candidate[k].as_f64())
            };
            let [Some(base), Some(local), Some(trend)] = values else {
                continue;
            };
            if actual <= 50. && base <= 50. {
                continue;
            }
            let bucket = stage(lead);
            let distance = (lead - bucket as f64 + 7.5).abs();
            let vote = votes
                .entry((bucket, day, target))
                .or_insert((f64::INFINITY, [0.; 3]));
            if distance < vote.0 {
                *vote = (distance, [base, local, trend].map(|p| (p - actual).abs()))
            }
        }
        let mut buckets: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for ((lead, day, _), (_, errors)) in votes {
            let (sum, n) = buckets
                .entry(lead)
                .or_default()
                .entry(day)
                .or_insert(([0.; 3], 0usize));
            for i in 0..3 {
                sum[i] += errors[i]
            }
            *n += 1;
        }
        let mut per_lead = json!({});
        for (lead, part) in buckets {
            let days = part.len();
            let samples: usize = part.values().map(|(_, n)| n).sum();
            let enough = days >= validation.days && samples >= validation.samples;
            let mae = [0, 1, 2].map(|i| {
                part.values()
                    .map(|(sum, n)| sum[i] / *n as f64)
                    .sum::<f64>()
                    / days as f64
            });
            let mut best = 0;
            for i in 1..3 {
                if enough
                    && validation.enabled[i - 1]
                    && mae[i] < mae[best] * (1. - validation.improvement)
                {
                    best = i
                }
            }
            per_lead[lead.to_string()] = json!({
                "method": (["calibrated","local","trend"][best]),
                "days": days,
                "samples": samples,
                "validated": enough,
                "mae_w": {"calibrated":mae[0],
                "local": mae[1],
                "trend": mae[2]}
            });
        }
        selected[group] = per_lead;
    }
    Ok(selected)
}

/// Index of the selected candidate, shared by AC and DC curves.
pub fn choose_correction(lead: f64, validation: &Value, mode: &str) -> usize {
    if !(0.0..120.).contains(&lead) {
        return 0;
    }
    let method = if mode == "auto" {
        validation[stage(lead).to_string()]["method"]
            .as_str()
            .unwrap_or("")
    } else {
        mode
    };
    match method {
        "local" => 1,
        "trend" => 2,
        _ => 0,
    }
}
