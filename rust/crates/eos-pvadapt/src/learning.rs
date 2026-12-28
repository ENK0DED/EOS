//! Measurement integration, daily training and candidate validation in prediction/pvakkuadapt.py.

use crate::{
    error::{Error, Result},
    model::{AdaptivePVModel, TrainingRow},
    numeric::clip_paco,
    quality::{Observation, Observations, Reading, select_corrections},
    response::{self, PairedRows, RESPONSE_VERSION, SolarSample, ValidationRows},
    series::Series,
    settings::Config,
    store::{ACCURACY_DAYS, Store, Stored},
    time::{DAY, HOUR, MINUTE, QUARTER, Stamp, Us, floor, from_milliseconds, milliseconds},
    trend::LocalPVTrendModel,
    weather::Curve,
};
use eos_data::timestamp::datetime_utc;
use eos_measurement::energy::{
    CoverageStatus, IntegrationMethod, MeasurementChannelSettings, Quantity, Unit, energy_intervals,
};
use eos_pydantic::value::Value as Py;
use eos_thermal::quality::{SampleQuality, SampleStatus};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn intervals(
    rows: &[Stored],
    channel: &MeasurementChannelSettings,
    start: Us,
    end: Us,
    flag: bool,
) -> Result<Vec<Reading>> {
    let mut points = Vec::new();
    let mut quality = Vec::new();
    for r in rows {
        let status = match r.quality.as_str() {
            "measured" => SampleStatus::Measured,
            "estimated" => SampleStatus::Estimated,
            "invalid" => SampleStatus::Invalid,
            "unavailable" => SampleStatus::Unavailable,
            _ => return Err(Error::value("Unknown PV measurement quality")),
        };
        points.push((
            datetime_utc(from_milliseconds(r.time_ms)?)?,
            r.value.map_or(Py::None, Py::Float),
        ));
        quality.push((
            r.time_ms as f64 / 1000.,
            SampleQuality {
                status,
                ..Default::default()
            },
        ))
    }
    let intervals = energy_intervals(
        &points,
        channel,
        &datetime_utc(start)?,
        &datetime_utc(end)?,
        &900.into(),
        Some(&quality),
        &[],
    )?;
    let mut result = Vec::new();
    for (i, interval) in intervals.iter().enumerate() {
        let left = start + i as i64 * QUARTER;
        let close = rows.partition_point(|r| r.time_ms < milliseconds(left + QUARTER));
        let first = rows
            .partition_point(|r| r.time_ms <= milliseconds(left))
            .saturating_sub(1);
        let supported = rows.get(first..=close).unwrap_or_default();
        let valid = interval.coverage_status == CoverageStatus::Complete
            && !supported.is_empty()
            && if flag {
                supported
                    .iter()
                    .all(|r| r.value == Some(0.) && r.quality == "measured")
            } else {
                interval.energy_wh.is_some_and(|x| x >= 0.)
                    && supported
                        .iter()
                        .all(|r| !matches!(r.quality.as_str(), "invalid" | "unavailable"))
            };
        let available = if valid {
            supported
                .iter()
                .map(|r| r.available_ms)
                .max()
                .map(from_milliseconds)
                .transpose()?
        } else {
            None
        };
        result.push(Reading {
            power: if valid {
                interval.energy_wh.unwrap_or(f64::NAN) * 4.
            } else {
                f64::NAN
            },
            eligible: valid,
            available,
        })
    }
    Ok(result)
}

/// Closed, time-weighted quarter hours and their latest supporting receipts.
pub fn measurements(store: &mut Store, c: &Config, cutoff: Us, days: i64) -> Result<Observations> {
    if !(1..=31).contains(&days) {
        return Err(Error::port("Invalid PV measurement window"));
    }
    let end = floor(cutoff, QUARTER);
    let start = end - days * DAY;
    let mut result: Observations = (0..days * 96)
        .map(|i| (start + i * QUARTER, Observation::default()))
        .collect();
    for p in &c.learning {
        if p.key.is_empty() {
            return Err(Error::value(
                "Each adaptive plane needs its own measurement_key.",
            ));
        }
        if p.channel.quantity != Quantity::Power || !matches!(p.channel.unit, Unit::W | Unit::KW) {
            return Err(Error::value(
                "Adaptive string measurements must be power in W or kW.",
            ));
        }
        let rows = store.samples(&p.key, start - HOUR, cutoff)?;
        let mut power = intervals(&rows, &p.channel, start, end, false)?;
        if let Some(key) = p.flag.as_ref().or(p.guard.as_ref()) {
            let mut flags = store.samples(key, start - HOUR, cutoff)?;
            if p.flag.is_none() {
                let maximum = p.maximum.ok_or_else(|| {
                    Error::value("A learning guard needs an explicit upper bound.")
                })?;
                for r in &mut flags {
                    r.value = r.value.map(|x| if x < maximum { 0. } else { 1. })
                }
            }
            let channel = MeasurementChannelSettings {
                quantity: Quantity::Power,
                unit: Unit::W,
                integration_method: Some(IntegrationMethod::Hold),
                max_gap_seconds: Some(p.gap.into()),
                interval_seconds: None,
                timestamp_reference: None,
            };
            for (r, guard) in power
                .iter_mut()
                .zip(intervals(&flags, &channel, start, end, true)?)
            {
                r.eligible = guard.eligible;
                r.available = r.available.max(guard.available)
            }
        } else {
            for r in &mut power {
                r.eligible = !p.sensitive
            }
        }
        if result.len() != power.len() {
            return Err(Error::port("Unexpected PV measurement grid"));
        }
        for (row, r) in result.values_mut().zip(power) {
            row.readings.insert(p.key.clone(), r);
        }
    }
    for row in result.values_mut() {
        let actual = c
            .learning
            .iter()
            .map(|p| row.readings[&p.key].power)
            .sum::<f64>();
        row.actual = actual.is_finite().then_some(actual);
        if !c.references.is_empty() {
            row.reference = row.truth(&c.references, cutoff)
        }
        row.available = row
            .readings
            .iter()
            .filter(|(k, _)| c.references.is_empty() || c.references.contains(k))
            .filter_map(|(_, r)| r.available)
            .max()
    }
    Ok(result)
}

pub(crate) fn vector(v: &Value) -> Result<Vec<f64>> {
    let invalid = || Error::port("Malformed PV coefficients");
    v.as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|x| x.as_f64().ok_or_else(invalid))
        .collect()
}

/// Refit at most once after the local training delay, keyed by signature and fit parameters.
pub fn models(store: &mut Store, c: &Config, sig: &str, issue: &Stamp) -> Result<Value> {
    fit_models(store, c, sig, issue, None)
}

fn fit_parameters(c: &Config) -> Value {
    let a = &c.adaptive;
    json!([
        2,
        c.days,
        c.min_days,
        a["calibration_outage_filter_enabled"],
        a["calibration_outage_threshold"],
        c.validation.window,
        c.validation.days,
        c.validation.samples,
        c.validation.improvement,
        c.nowcast,
        c.trend,
        c.total,
        a["total_curtailment_sensitive"],
        a["total_curtailment_key"],
        a["total_learning_guard_key"],
        a["total_learning_guard_max"],
        a["total_learning_guard_max_gap_seconds"],
        c.learning
            .iter()
            .map(|p| json!([p.key, p.group, p.flag, p.guard, p.maximum, p.gap]))
            .collect::<Vec<_>>()
    ])
}

fn fit_models(
    store: &mut Store,
    c: &Config,
    sig: &str,
    issue: &Stamp,
    manual: Option<Observations>,
) -> Result<Value> {
    let midnight = c.zone.normalize(issue.us)?;
    let day = c.zone.date_text(midnight);
    let ready = issue.us >= midnight + c.delay * MINUTE;
    let params = fit_parameters(c);
    let automatic = manual.is_none();
    let observed = if let Some(observed) = manual {
        observed
    } else {
        let saved = store.metadata("daily_models", None)?;
        if saved["signature"] == sig
            && saved["fit_parameters"] == params
            && (!ready || (saved["day"] == day && saved["after_delay"] == true))
        {
            return Ok(saved);
        }
        let observed = measurements(store, c, issue.us, c.days)?;
        store.resolve(sig, &observed, issue.us)?;
        observed
    };
    let baselines = store.baselines(sig, issue.us - (c.days + 1) * DAY, issue.us)?;
    let mut gains = json!({});
    for p in &c.learning {
        let mut model = AdaptivePVModel {
            timezone: c.zone.key().into(),
            learning_days: c.days,
            min_days: c.min_days,
            half_life_days: 14.,
            outage_threshold: c.outage,
            allow_partial_days: p.sensitive || p.guarded(),
            ..Default::default()
        };
        if !p.disabled() {
            let history = observed
                .iter()
                .map(|(&time, r)| {
                    let reading = r.readings[&p.key];
                    let raw = baselines.get(&time).and_then(|b| {
                        if c.total.is_some() {
                            b["plane_raw"]
                                .as_object()?
                                .values()
                                .map(Value::as_f64)
                                .sum()
                        } else {
                            b["plane_raw"][&p.key].as_f64()
                        }
                    });
                    TrainingRow {
                        time,
                        raw_power: raw.unwrap_or(f64::NAN),
                        measured_power: if reading.eligible {
                            reading.power
                        } else {
                            f64::NAN
                        },
                        available_at: reading.available,
                    }
                })
                .collect::<Vec<_>>();
            model.fit(&history, issue.us)?;
        }
        let policy = if p.guard.is_some() {
            "configured_guard"
        } else if p.flag.is_some() {
            "status_flag"
        } else if p.sensitive {
            "disabled"
        } else {
            "unrestricted"
        };
        gains[&p.key] = json!({
            "gain": model.gain,
            "shape": model.shape,
            "days": model.trained_days,
            "curtailed": p.sensitive,
            "curtailment_key": p.flag,
            "learning_guard_key": p.guard,
            "learning_guard_max": p.maximum,
            "eligibility_policy": policy,
            "eligible_intervals": observed.values().filter(|r|r.readings[&p.key].eligible).count()
        });
    }
    drop(baselines);
    let mut samples = store.training(sig, issue.us, c.days)?;
    samples.retain(|s| observed.get(&s.time).is_some_and(|r| r.reference.is_some()));
    let mut trend = LocalPVTrendModel {
        timezone: c.zone.key().into(),
        learning_days: c.days,
        min_days: c.min_days,
        scale_features: true,
        ..Default::default()
    };
    trend.fit(&samples, issue.us)?;
    drop(samples);
    let validation_start = c.zone.add_days(midnight, -c.validation.window)?;
    let rows = store.validation_rows(sig, validation_start, midnight)?;
    let reference = c
        .groups
        .iter()
        .find(|(_, keys)| {
            keys.len() == c.references.len() && keys.iter().all(|k| c.references.contains(k))
        })
        .map(|(name, _)| name.as_str());
    let selection =
        select_corrections(&rows, &observed, &c.groups, issue, reference, c.validation)?;
    let model = json!({
        "signature": sig,
        "day": day,
        "fitted_at": issue.isoformat(),
        "after_delay": ready,
        "fit_parameters": params,
        "gains": gains,
        "coefficients": trend.coefficients,
        "training_counts": trend.training_counts,
        "selection": selection
    });
    if automatic {
        // Keep the full elapsed response window and local validation days,
        // including a possible 25-hour day. Lead time precedes the target.
        let start = (issue.us - c.days.max(c.validation.window) * DAY).min(validation_start);
        store.prune_history(issue.us, c.retention, Some((sig, start)))?;
    }
    store.metadata("daily_models", Some(&model))?;
    Ok(model)
}

/// Refit both model families against local evidence without pruning or issuing a forecast.
pub fn retrain(store: &mut Store, c: &Config, now: Us) -> Result<()> {
    let issue = Stamp::new(now, c.zone.clone());
    let sig = c.signature(&store.metadata("profiles", None)?)?;
    let observed = measurements(store, c, now, c.days)?;
    store.resolve(&sig, &observed, now)?;
    store.atomic(|store| {
        let model = fit_models(store, c, &sig, &issue, Some(observed))?;
        if !trained(&model, c.min_days) {
            return Err(Error::value("Insufficient eligible PV history"));
        }
        store.metadata("response_models", Some(&Value::Null))?;
        responses(store, c, &sig, &issue, &model)?;
        Ok(())
    })
}

fn trained(model: &Value, minimum: i64) -> bool {
    model["coefficients"]
        .as_object()
        .is_some_and(|m| !m.is_empty())
        || model["gains"].as_object().is_some_and(|gains| {
            gains
                .values()
                .any(|gain| gain["days"].as_i64().is_some_and(|days| days >= minimum))
        })
}

/// Return only fits compatible with the installation. Diagnostics describe the last issue.
pub fn model_status(store: &mut Store, c: &Config) -> Result<Value> {
    let sig = c.signature(&store.metadata("profiles", None)?)?;
    let model = store.metadata("daily_models", None)?;
    let status = store.metadata("status", None)?;
    let current = model["signature"] == sig && model["fit_parameters"] == fit_parameters(c);
    let (samples, archive) = store.training_history(&sig)?;
    let days = current.then(|| crate::diagnostics::training_days(&model));
    let accuracy = store.accuracy(&sig, eos_time::context::now_us())?;
    Ok(json!({
        "trained": current && trained(&model, c.min_days),
        "fitted_at": current.then_some(&model["fitted_at"]),
        "days": days,
        "usable_days": days,
        "minimum": c.min_days,
        "samples": samples,
        "can_train": archive["baselines"] != 0 && samples > 0,
        "archive": archive,
        "accuracy_window_days": ACCURACY_DAYS,
        "accuracy": accuracy,
        "status": if status["signature"] == sig {status} else {Value::Null}
    }))
}

pub(crate) fn total(curves: &[Curve], indices: &[usize], i: usize) -> f64 {
    if indices.is_empty() {
        return f64::NAN;
    }
    indices.iter().map(|&j| curves[j].ac[i]).sum()
}

pub(crate) fn calibrate(
    c: &Config,
    index: &[Us],
    raw: &[Curve],
    gains: &Value,
) -> Result<Vec<Curve>> {
    let mut corrected = raw.to_vec();
    for p in &c.learning {
        let gain = &gains[&p.key];
        let model = AdaptivePVModel {
            timezone: c.zone.key().into(),
            gain: gain["gain"]
                .as_f64()
                .ok_or_else(|| Error::port("Missing PV gain"))?,
            shape: vector(&gain["shape"])?,
            ..Default::default()
        };
        let indices = c.indices(std::slice::from_ref(&p.key));
        let input = Series::new(
            index.to_vec(),
            (0..index.len()).map(|i| total(raw, &indices, i)).collect(),
        )?;
        let values = model.predict(&input, 0., 15)?;
        for j in indices {
            for (i, &v) in values.iter().enumerate() {
                let factor = if input.values[i] > 0. {
                    v / input.values[i]
                } else {
                    model.gain
                };
                corrected[j].ac[i] = clip_paco(raw[j].ac[i] * factor, c.planes[j].inverter_paco);
                if let Some(dc) = corrected[j].dc.get_mut(i) {
                    *dc *= factor
                }
            }
        }
    }
    Ok(corrected)
}

/// Validate long-range candidates only against the archive of actual issues.
pub fn responses(
    store: &mut Store,
    c: &Config,
    sig: &str,
    issue: &Stamp,
    models: &Value,
) -> Result<Value> {
    let v = c.validation;
    let identity = json!([
        sig,
        models["fitted_at"],
        RESPONSE_VERSION,
        c.solar,
        c.weather,
        v.days,
        v.samples,
        v.improvement
    ]);
    let saved = store.metadata("response_models", None)?;
    if saved["identity"] == identity {
        return Ok(saved);
    }
    let days = c.days.max(v.window);
    let observed = measurements(store, c, issue.us, days)?;
    let baseline = store.baselines(sig, issue.us - c.days * DAY, issue.us)?;
    let index = baseline.keys().copied().collect::<Vec<_>>();
    let raw = c
        .keys
        .iter()
        .map(|key| Curve {
            ac: baseline
                .values()
                .map(|r| r["plane_raw"][key].as_f64().unwrap_or(f64::NAN))
                .collect(),
            dc: vec![],
        })
        .collect::<Vec<_>>();
    drop(baseline);
    let calibrated = calibrate(c, &index, &raw, &models["gains"])?;
    drop(raw);
    let mut solar = json!({});
    for (j, p) in c.learning.iter().enumerate() {
        let others = c
            .references
            .iter()
            .filter(|k| **k != p.key)
            .cloned()
            .collect::<Vec<_>>();
        let mut history = Vec::new();
        if c.solar && !others.is_empty() && c.total.is_none() {
            let indices = c.indices(&others);
            for (i, &time) in index.iter().enumerate() {
                let Some(row) = observed.get(&time) else {
                    continue;
                };
                let base = total(&calibrated, &indices, i);
                let r = row.readings[&p.key];
                if base > 0.
                    && r.eligible
                    && let Some(measured) = row.truth(&others, issue.us)
                {
                    history.push(SolarSample {
                        time,
                        base: calibrated[j].ac[i],
                        actual: r.power,
                        common: measured / base,
                        available: r.available,
                    })
                }
            }
        }
        let mut fitted =
            response::fit_solar_response(&history, issue, c.lat, c.lon, c.min_days as usize)?;
        fitted["reference_keys"] = json!(others);
        solar[&p.key] = fitted;
    }
    drop(calibrated);
    let midnight = c.zone.normalize(issue.us)?;
    let start = milliseconds(c.zone.add_days(midnight, -v.window)?);
    let mut all = PairedRows::default();
    let mut groups: BTreeMap<_, _> = c
        .groups
        .keys()
        .map(|g| (g, ValidationRows::default()))
        .collect();
    // Only the weather fit needs member powers. The observation grid bounds
    // its winners to three per quarter-hour over at most 30 days.
    store.iter_long_rows(sig, issue.us - days * DAY, midnight, |mut row| {
        if c.weather && !c.references.is_empty() {
            all.add(response::pair_row(
                &row,
                &observed,
                &c.references,
                issue,
                None,
            )?)
        }
        if row["target_ms"].as_i64().is_some_and(|t| t >= start) {
            row["members"] = Value::Null;
            for (&group, part) in &mut groups {
                part.add(response::pair_row(
                    &row,
                    &observed,
                    &c.groups[group],
                    issue,
                    Some(RESPONSE_VERSION),
                )?)
            }
        }
        Ok(())
    })?;
    let weather = if c.weather {
        response::fit_weather_response(all.rows(), c.min_days as usize, v.samples)
    } else {
        json!({})
    };
    let mut selection = json!({});
    for (group, part) in groups {
        selection[group] = part.select(crate::quality::Validation {
            enabled: [c.solar, c.weather],
            ..v
        })
    }
    let result = json!({
        "identity": identity,
        "fitted_at": issue.isoformat(),
        "solar": solar,
        "weather": weather,
        "selection": selection,
        "validation_source": "issued_candidates",
        "response_version": RESPONSE_VERSION,
        "message": "Empirical angular response, not a measured horizon; new candidates remain shadowed until validated."
    });
    store.metadata("response_models", Some(&result))
}
