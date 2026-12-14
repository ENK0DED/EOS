//! Angular and issued-weather response (prediction/pvakkuadaptresponse.py).

use crate::error::{Error, Result};
use crate::numeric::{Matrix, clip, dot, mean, quantile, solve, std as deviation};
use crate::quality::{Observations, Validation};
use crate::time::{Date, Stamp, Us, from_milliseconds, seconds};
use eos_numeric::{np, py};
use eos_pvlib::{
    prediction::pvakkuadaptresponse::solar_basis_angles,
    times::{DatetimeIndex, Unit},
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Version of issued long candidates.
pub const RESPONSE_VERSION: i64 = 2;
/// Long-horizon ranges.
pub const LEADS: [&str; 3] = ["2-6h", "6-24h", "24-48h"];
const METHODS: [&str; 3] = ["calibrated", "solar", "weather"];

/// The horizon of an issued input in minutes.
pub fn lead_bucket(minutes: f64) -> Option<&'static str> {
    match minutes {
        120.0..360.0 => Some(LEADS[0]),
        360.0..1440.0 => Some(LEADS[1]),
        1440.0..=2880.0 => Some(LEADS[2]),
        _ => None,
    }
}

pub(crate) fn time_index(times: &[Us]) -> Result<DatetimeIndex> {
    let ns = times
        .iter()
        .map(|t| {
            t.checked_mul(1000)
                .ok_or_else(|| Error::port("PV timestamp outside nanosecond range"))
        })
        .collect::<Result<_>>()?;
    DatetimeIndex::new(ns, Unit::Microsecond).map_err(|e| Error::port(e.to_string()))
}

/// Normalized 9 by 5 Gaussian basis at the center of each interval.
pub fn solar_basis(times: &[Us], lat: f64, lon: f64) -> Result<Vec<[f64; 45]>> {
    let solar = solar_basis_angles(&time_index(times)?, lat, lon)
        .map_err(|e| Error::port(e.to_string()))?;
    Ok(solar
        .azimuth
        .iter()
        .zip(solar.apparent_elevation)
        .map(|(az, el)| {
            let weights: [f64; 45] = std::array::from_fn(|i| {
                let a = ((az - (i / 5 * 40) as f64 + 540.) % 360. - 180.) / 30.;
                let e = (el - (i % 5 * 20) as f64) / 14.;
                (-0.5 * (a * a)).exp() * (-0.5 * (e * e)).exp()
            });
            let total = np::maximum(np::sum(&weights), 1e-9);
            weights.map(|w| w / total)
        })
        .collect())
}

/// One eligible differential measurement.
#[derive(Debug, Clone, Copy)]
pub struct SolarSample {
    /// Interval start.
    pub time: Us,
    /// Calibrated power.
    pub base: f64,
    /// Measured power.
    pub actual: f64,
    /// Independent measured to predicted ratio.
    pub common: f64,
    /// Availability of all channels.
    pub available: Option<Us>,
}

/// Regularized angular response, including support per knot.
pub fn fit_solar_response(
    history: &[SolarSample],
    issue: &Stamp,
    lat: f64,
    lon: f64,
    minimum: usize,
) -> Result<Value> {
    let today = issue.zone.normalize(issue.us)?;
    let mut pairs: Vec<_> = history
        .iter()
        .filter(|r| {
            r.time < today
                && r.available.is_some_and(|t| t <= issue.us)
                && r.base.is_finite()
                && r.base > 0.
                && r.actual.is_finite()
                && r.actual >= 0.
                && (0.35..=2.5).contains(&r.common)
        })
        .collect();
    let scale = quantile(&pairs.iter().map(|r| r.base).collect::<Vec<_>>(), 0.9);
    pairs.retain(|r| r.base > scale * 0.05);
    let days = pairs
        .iter()
        .map(|r| issue.zone.date(r.time))
        .collect::<BTreeSet<_>>()
        .len();
    let mut out =
        json!({"coefficients":vec![0.;45],"days":days,"samples":pairs.len(),"fitted":false});
    if days < minimum || pairs.len() < 48 {
        return Ok(out);
    }
    let basis = solar_basis(&pairs.iter().map(|r| r.time).collect::<Vec<_>>(), lat, lon)?;
    let mut a = Matrix::zeros(45);
    let mut b = [0.; 45];
    let mut support: [BTreeSet<Date>; 45] = std::array::from_fn(|_| BTreeSet::new());
    for (r, x) in pairs.iter().zip(basis) {
        let y = clip(r.actual / r.base / r.common, 0.35, 1.8) - 1.;
        let w = (-seconds(issue.us - r.time) / 86400. / 14.).exp2()
            * np::minimum(1., r.base / scale)
            * np::minimum(1., 0.35 / np::maximum(y.abs(), 1e-9));
        for (i, &v) in x.iter().enumerate() {
            if v > 0.1 {
                support[i].insert(issue.zone.date(r.time));
            }
            b[i] += v * (w * y);
            for (j, &u) in x.iter().enumerate() {
                a.add(i, j, v * (w * u))
            }
        }
    }
    for i in 0..45 {
        a.add(i, i, 8.)
    }
    let mut coef = solve(&a, &b)?;
    let counts = support.map(|s| s.len());
    for (v, n) in coef.iter_mut().zip(counts) {
        *v = if n < minimum { 0. } else { clip(*v, -0.5, 0.5) }
    }
    out["coefficients"] = json!(coef);
    out["support_days"] = json!(counts.as_slice());
    out["fitted"] = json!(true);
    Ok(out)
}

/// Apply a validated response, retaining the identity for an absent model.
pub fn solar_factors(basis: &[[f64; 45]], model: &Value) -> Result<Vec<f64>> {
    let Some(c) = model.get("coefficients") else {
        return Ok(vec![1.; basis.len()]);
    };
    let invalid = || Error::value("Invalid adaptive solar response");
    let values = c
        .as_array()
        .filter(|v| v.len() == 45)
        .ok_or_else(invalid)?
        .iter()
        .map(|v| v.as_f64().filter(|x| x.is_finite()).ok_or_else(invalid))
        .collect::<Result<Vec<_>>>()?;
    Ok(basis
        .iter()
        .map(|x| clip(1. + dot(x, &values), 0.5, 1.5))
        .collect())
}

/// Weather class from predicted clearness.
pub fn regime(clearness: f64) -> &'static str {
    if clearness < 0.3 {
        "cloudy"
    } else if clearness < 0.7 {
        "mixed"
    } else {
        "clear"
    }
}

/// Joined observation and frozen predictions.
#[derive(Debug, Clone)]
pub struct Pair {
    /// Target in epoch milliseconds.
    pub target_ms: i64,
    /// Lead range.
    pub bucket: &'static str,
    /// Local date.
    pub day: Date,
    /// Distance from range center.
    pub distance: f64,
    /// Measured power.
    pub actual: f64,
    /// Clear sky power.
    pub sky: f64,
    /// Calibrated, solar and weather powers.
    pub values: [f64; 3],
    /// Power by weather member.
    pub members: BTreeMap<String, f64>,
}

/// Join a frozen weather issue with a previous-day observation.
pub fn pair_row(
    row: &Value,
    observations: &Observations,
    keys: &[String],
    issue: &Stamp,
    version: Option<i64>,
) -> Result<Option<Pair>> {
    let (Some(target_ms), Some(issued), Some(v)) = (
        row["target_ms"].as_i64(),
        row["issued_ms"].as_i64(),
        row["response_version"].as_i64(),
    ) else {
        return Ok(None);
    };
    let time = from_milliseconds(target_ms)?;
    let lead = seconds(time - from_milliseconds(issued)?) / 60.;
    let Some(bucket) = lead_bucket(lead) else {
        return Ok(None);
    };
    if time >= issue.zone.normalize(issue.us)?
        || !matches!(v, 1 | RESPONSE_VERSION)
        || version.is_some_and(|wanted| wanted != v)
    {
        return Ok(None);
    }
    let Some(actual) = observations
        .get(&time)
        .and_then(|r| r.truth(keys, issue.us))
    else {
        return Ok(None);
    };
    let total = |method: &str| {
        keys.iter()
            .map(|k| row["planes"][k][method].as_f64().unwrap_or(f64::NAN))
            .sum::<f64>()
    };
    let values = METHODS.map(total);
    let sky = total("sky");
    if !values.iter().all(|v| v.is_finite())
        || actual < 0.
        || !sky.is_finite()
        || sky <= 0.
        || py::max(actual, values[0]) < sky * 0.02
    {
        return Ok(None);
    }
    let members = row["members"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, m)| {
            (
                name.clone(),
                keys.iter().map(|k| m[k].as_f64().unwrap_or(f64::NAN)).sum(),
            )
        })
        .collect();
    let center = match bucket {
        "2-6h" => 240.,
        "6-24h" => 900.,
        _ => 2160.,
    };
    Ok(Some(Pair {
        target_ms,
        bucket,
        day: issue.zone.date(time),
        distance: (lead - center).abs(),
        actual,
        sky,
        values,
        members,
    }))
}

/// Streaming deduplication in order of first appearance.
#[derive(Default)]
pub struct PairedRows {
    positions: BTreeMap<(i64, &'static str), usize>,
    rows: Vec<Pair>,
}
impl PairedRows {
    /// Closest to the center wins, first on ties.
    pub fn add(&mut self, pair: Option<Pair>) {
        if let Some(p) = pair {
            let i = *self
                .positions
                .entry((p.target_ms, p.bucket))
                .or_insert(self.rows.len());
            if let Some(prior) = self.rows.get_mut(i) {
                if p.distance < prior.distance {
                    *prior = p
                }
            } else {
                self.rows.push(p)
            }
        }
    }
    /// One vote per target and horizon.
    pub fn rows(&self) -> &[Pair] {
        &self.rows
    }
}

fn daily_average(part: &[&Pair], error: impl Fn(&Pair) -> f64) -> f64 {
    let mut days = BTreeMap::new();
    for row in part {
        let (sum, n) = days.entry(row.day).or_insert((0., 0.));
        *sum += error(row);
        *n += 1.;
    }
    days.values().map(|(sum, n)| sum / n).sum::<f64>() / days.len() as f64
}

/// Learn weights of complete-link member families and regime factors.
pub fn fit_weather_response(pairs: &[Pair], minimum: usize, samples: usize) -> Value {
    let mut out = json!({});
    for bucket in LEADS {
        let mut part: Vec<_> = pairs.iter().filter(|r| r.bucket == bucket).collect();
        let mut names: Vec<_> = part
            .first()
            .map(|r| r.members.keys().map(String::as_str).collect())
            .unwrap_or_default();
        names.retain(|&name| part.iter().all(|r| r.members.contains_key(name)));
        part.retain(|r| {
            r.sky.is_finite()
                && r.sky > 0.
                && r.actual.is_finite()
                && r.actual >= 0.
                && names
                    .iter()
                    .all(|&n| r.members[n].is_finite() && r.members[n] >= 0.)
        });
        let days = part.iter().map(|r| r.day).collect::<BTreeSet<_>>().len();
        out[bucket] =
            json!({"days":days,"samples":part.len(),"weights":{},"regimes":{},"fitted":false});
        if names.is_empty() || days < minimum || part.len() < samples {
            continue;
        }
        let mut groups: Vec<Vec<&str>> = Vec::new();
        let mut errors = json!({});
        for &name in &names {
            errors[name] = json!(daily_average(&part, |r| (r.members[name] - r.actual).abs()));
            if let Some(group) = groups.iter_mut().find(|g| {
                g.iter().all(|&other| {
                    part.iter().all(|r| {
                        (r.members[name] / r.sky - r.members[other] / r.sky).abs() <= 0.001
                    })
                })
            }) {
                group.push(name)
            } else {
                groups.push(vec![name])
            }
        }
        let scores: Vec<_> = groups
            .iter()
            .map(|g| {
                let e = daily_average(&part, |r| {
                    (g.iter().map(|&name| r.members[name]).sum::<f64>() / g.len() as f64 - r.actual)
                        .abs()
                        / r.sky
                });
                1. / py::pow(py::max(e, 0.01), 2.)
            })
            .collect();
        let total = np::sum(&scores);
        let prior = minimum as f64 / (days + minimum) as f64;
        let mut weights = BTreeMap::new();
        for (g, score) in groups.iter().zip(scores) {
            let family = prior / groups.len() as f64 + (1. - prior) * score / total;
            for &name in g {
                weights.insert(name, family / g.len() as f64);
            }
        }
        let mut regimes: BTreeMap<_, BTreeMap<_, _>> = BTreeMap::new();
        for r in part {
            let p = weights.iter().map(|(&n, w)| w * r.members[n]).sum::<f64>() / r.sky;
            let (predicted, measured) = regimes
                .entry(regime(p))
                .or_default()
                .entry(r.day)
                .or_insert((0., 0.));
            *predicted += p;
            *measured += r.actual / r.sky;
        }
        let mut counts = json!({});
        for (name, daily) in regimes {
            let ratios: Vec<_> = daily
                .values()
                .filter(|(p, _)| *p > 0.)
                .map(|(p, m)| clip(m / p, 0.5, 1.5))
                .collect();
            counts[name] = json!(ratios.len());
            if ratios.len() >= minimum {
                out[bucket]["regimes"][name] =
                    json!((np::sum(&ratios) + minimum as f64) / (ratios.len() + minimum) as f64);
            }
        }
        let model = &mut out[bucket];
        model["weights"] = json!(weights);
        model["member_mae_w"] = errors;
        model["member_groups"] = json!(groups);
        model["regime_days"] = counts;
        model["prior_days"] = json!(minimum);
        model["fitted"] = json!(true);
    }
    out
}

type DailyErrors = BTreeMap<Date, ([f64; 3], [f64; 3], usize)>;

/// Archive rows arrive in target order. Once a target changes, only its
/// winners' daily sums are needed for validation, even across page breaks.
#[derive(Default)]
pub(crate) struct ValidationRows {
    pending: PairedRows,
    errors: BTreeMap<&'static str, DailyErrors>,
}

impl ValidationRows {
    pub(crate) fn add(&mut self, pair: Option<Pair>) {
        let Some(pair) = pair else { return };
        if self
            .pending
            .rows
            .first()
            .is_some_and(|p| p.target_ms != pair.target_ms)
        {
            self.flush();
        }
        self.pending.add(Some(pair));
    }

    fn flush(&mut self) {
        for pair in self.pending.rows.drain(..) {
            accumulate(&mut self.errors, &pair);
        }
        self.pending.positions.clear();
    }

    pub(crate) fn select(mut self, validation: Validation) -> Value {
        self.flush();
        select_daily(self.errors, validation)
    }
}

fn accumulate(errors: &mut BTreeMap<&'static str, DailyErrors>, r: &Pair) {
    let (abs, energy, count) = errors
        .entry(r.bucket)
        .or_default()
        .entry(r.day)
        .or_default();
    for i in 0..3 {
        let err = r.values[i] - r.actual;
        abs[i] += err.abs();
        energy[i] += err;
    }
    *count += 1;
}

/// Select in sequence with day-block, energy and recent-stability guards.
pub fn select_responses(pairs: &[Pair], validation: Validation) -> Value {
    let mut errors = BTreeMap::new();
    for pair in pairs {
        accumulate(&mut errors, pair);
    }
    select_daily(errors, validation)
}

fn select_daily(mut errors: BTreeMap<&'static str, DailyErrors>, validation: Validation) -> Value {
    let mut result = json!({});
    for bucket in LEADS {
        let daily = errors.remove(bucket).unwrap_or_default();
        let samples: usize = daily.values().map(|(_, _, n)| n).sum();
        let days = daily.len();
        let enough = days >= validation.days && samples >= validation.samples;
        let mut value = json!({
            "method": "calibrated",
            "days": days,
            "samples": samples,
            "validated": enough,
            "mae_w": {},
            "daily_energy_error_kwh": {}
        });
        if days > 0 {
            let mae = [0, 1, 2].map(|i| {
                daily
                    .values()
                    .map(|(abs, _, n)| abs[i] / *n as f64)
                    .sum::<f64>()
                    / days as f64
            });
            let energy = [0, 1, 2].map(|i| {
                daily
                    .values()
                    .map(|(_, e, _)| e[i].abs() * 0.25 / 1000.)
                    .sum::<f64>()
                    / days as f64
            });
            let mut best = 0;
            for (i, name) in METHODS.into_iter().enumerate() {
                value["mae_w"][name] = json!(mae[i]);
                value["daily_energy_error_kwh"][name] = json!(energy[i]);
                if i == 0 {
                    continue;
                }
                let delta: Vec<_> = daily
                    .values()
                    .map(|(abs, _, n)| abs[best] / *n as f64 - abs[i] / *n as f64)
                    .collect();
                let margin = mean(&delta) - 2. * deviation(&delta, 1) / (days as f64).sqrt();
                let recent = mean(&delta[days.saturating_sub(validation.days)..]);
                value["evidence"][name] =
                    json!({"lower_margin_w":margin,"recent_improvement_w":recent});
                if validation.enabled[i - 1]
                    && enough
                    && mae[i] < mae[best] * (1. - validation.improvement)
                    && energy[i] <= energy[best] * 1.02
                    && delta.iter().filter(|&&d| d > 0.).count() as f64 / days as f64 >= 0.6
                    && margin > validation.improvement * mae[best]
                    && recent > 0.
                {
                    best = i
                }
            }
            value["method"] = json!(METHODS[best]);
        }
        result[bucket] = value;
    }
    result
}
