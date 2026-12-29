//! PVForecastAdaptiveAkkudoktor in prediction/pvakkuadapt.py.

use crate::{
    diagnostics::diagnostics,
    error::{Error, Result},
    learning::{self, calibrate, total},
    model::{NowcastOptions, ReferenceRow, apply_local_nowcast},
    numeric::clip_paco,
    quality::{Observations, choose_correction},
    response::{self, lead_bucket},
    series::Series,
    settings::Config,
    store::{Sample, Store},
    time::{HOUR, QUARTER, Stamp, Us, floor, isoformat, seconds},
    trend::{self, FEATURES, Features, LocalPVTrendModel},
    weather::{self, Curve, Input, Physical},
};
use eos_data::{
    record::RecordClass,
    sequence::DataSequence,
    timestamp::{Bound, DbTimestamp, datetime_utc, instant_us},
};
use eos_numeric::{np, py};
use eos_pydantic::{
    schema::{Field, Type},
    value::Value as Py,
};
use eos_requests::Transport;
use eos_time::context::now_us;
use serde_json::{Value, json};
use std::{borrow::Cow, cell::RefCell, collections::BTreeMap};

/// Provider ID of the adaptive forecast.
pub const PROVIDER_ID: &str = "PVForecastAdaptiveAkkudoktor";
/// Module of the messages, below `akkudoktoreos`.
const MODULE: &str = "prediction.pvakkuadapt";
/// Fields written at each interval start, in update order.
pub const FIELDS: [&str; 14] = [
    "pvforecast_ac_power",
    "pvforecast_dc_power",
    "pvforecast_adaptive_raw_ac_power",
    "pvforecast_adaptive_calibrated_ac_power",
    "pvforecast_adaptive_nowcast_delta",
    "pvforecast_adaptive_reference_power",
    "pvforecast_adaptive_training_days",
    "pvforecast_adaptive_training_samples",
    "pvforecast_adaptive_state_code",
    "pvforecast_adaptive_weather_weight",
    "pvforecast_adaptive_solar_ac_power",
    "pvforecast_adaptive_weather_ac_power",
    "pvforecast_adaptive_long_validation_days",
    "pvforecast_adaptive_long_active",
];

/// Record type for a sequence holding the issued values.
pub fn record_class() -> RecordClass {
    RecordClass::new(
        "PVForecastAdaptiveAkkudoktorDataRecord",
        None,
        &[],
        |mut b| {
            b = b.module("akkudoktoreos.prediction.pvakkuadapt");
            for (k, description) in [
                (FIELDS[1], "Total DC power (W)."),
                (FIELDS[0], "Total AC power (W)."),
            ] {
                let extra =
                    crate::settings::dict([("description".into(), Py::Str(description.into()))]);
                b = b.field(
                    k,
                    Type::optional(Type::Float),
                    Field::default(Py::None).json_schema_extra(extra),
                );
            }
            for &k in &FIELDS[2..] {
                b = b.field(k, Type::optional(Type::Float), Field::default(Py::None))
            }
            b
        },
    )
}

/// Inputs read outside the provider. Keep a single store on its owning worker.
pub struct AdaptiveInputs<'a> {
    /// Validated settings and measurement channels.
    pub config: &'a Config,
    /// Start of the energy management run.
    pub ems_start: Us,
    /// Prediction horizon, hours.
    pub hours: i64,
    /// Monthly turbidity at the location from pvlib's lookup grid.
    pub linke: [u8; 12],
    /// Archive associated with this output directory and database.
    pub store: &'a RefCell<Store>,
    /// Ordinary measurement records for the last three hours.
    pub measurements: &'a [Sample],
    /// A valid cached Open-Meteo response supplied by the local provider cache.
    pub cached: Option<&'a Py>,
    /// Bypass the cache.
    pub force_update: bool,
}

fn usable(sequence: &mut DataSequence, start: Us) -> Result<bool> {
    let class = sequence.record_class().clone();
    let mut found = false;
    sequence.visit_records(
        Bound::At(DbTimestamp::from_instant(start)),
        Bound::End,
        |r| {
            if let Some(dt) = r.date_time()
                && instant_us(dt)? >= start
                && matches!(class.get_or_none(r,FIELDS[0]),Py::Float(f) if f.is_finite())
            {
                found = true;
            }
            Ok(())
        },
    )?;
    Ok(found)
}

fn sync(store: &mut Store, c: &Config, samples: &[Sample], issue: Us) -> Result<()> {
    let mut batch = Vec::new();
    for r in samples {
        if !(issue - 3 * HOUR..=issue).contains(&r.time) || !c.sample_keys.contains(&r.key) {
            continue;
        }
        let mut sample = r.clone();
        if sample.value.is_none_or(|x| !x.is_finite() || x < 0.) {
            sample.value = None;
            sample.quality = "invalid".into()
        }
        batch.push(sample)
    }
    if !batch.is_empty() {
        store.import_samples(&batch, issue)?;
    }
    Ok(())
}

fn limit(curves: &mut [Curve], i: usize, capacity: f64) {
    let sum = curves.iter().map(|p| p.ac[i]).sum::<f64>();
    if capacity > 0. && sum > capacity {
        for p in curves {
            p.ac[i] *= capacity / sum
        }
    }
}

fn angular(c: &Config, mut curves: Vec<Curve>, factors: &[Vec<f64>]) -> Vec<Curve> {
    for ((curve, plane), factor) in curves.iter_mut().zip(&c.planes).zip(factors) {
        for (i, &f) in factor.iter().enumerate() {
            curve.ac[i] = clip_paco(curve.ac[i] * f, plane.inverter_paco);
            curve.dc[i] *= f;
        }
    }
    curves
}

struct Long {
    solar: Vec<Curve>,
    weather: Vec<Curve>,
    members: BTreeMap<String, Vec<Curve>>,
}
struct Run<'a> {
    c: &'a Config,
    issue: &'a Stamp,
    physical: &'a Physical,
    base: Vec<Curve>,
    clear: Vec<Curve>,
    models: &'a Value,
    responses: &'a Value,
    future: Vec<usize>,
}
impl Run<'_> {
    fn long_candidates(&self, input: &Input, linke: &[u8; 12], profiles: &Value) -> Result<Long> {
        let c = self.c;
        let index = &self.physical.index;
        let basis = response::solar_basis(index, c.lat, c.lon)?;
        let factors = c
            .keys
            .iter()
            .map(|k| {
                if c.solar {
                    response::solar_factors(&basis, &self.responses["solar"][k])
                } else {
                    Ok(vec![1.; index.len()])
                }
            })
            .collect::<Result<Vec<_>>>()?;
        let mut solar = angular(c, self.base.clone(), &factors);
        let mut members = BTreeMap::new();
        if c.weather {
            for name in &c.models {
                let Some(member) = input.weather_frame(c, now_us(), Some(name))? else {
                    continue;
                };
                let raw = input.physical_frames(c, &member, linke, profiles)?.raw;
                members.insert(
                    name.clone(),
                    angular(
                        c,
                        calibrate(c, index, &raw, &self.models["gains"])?,
                        &factors,
                    ),
                );
            }
        }
        let mut weather = solar.clone();
        let refs = if c.total.is_some() {
            (0..c.keys.len()).collect()
        } else {
            c.indices(&c.references)
        };
        for &i in &self.future {
            limit(&mut solar, i, c.capacity);
            if let Some(bucket) = lead_bucket(seconds(index[i] - self.issue.us) / 60.) {
                let fitted = &self.responses["weather"][bucket];
                if let Some(weights) = fitted["weights"].as_object().filter(|w| !w.is_empty()) {
                    let mix: Option<Vec<_>> = weights
                        .iter()
                        .map(|(name, w)| {
                            let m = members.get(name)?;
                            let weight = w.as_f64()?;
                            m.iter().all(|p| p.ac[i].is_finite()).then_some((m, weight))
                        })
                        .collect();
                    if let Some(mix) = mix {
                        let sky = refs
                            .iter()
                            .map(|&j| self.clear[j].ac[i])
                            .filter(|v| !v.is_nan())
                            .sum::<f64>();
                        let ac = |j: usize| mix.iter().map(|(p, w)| p[j].ac[i] * w).sum::<f64>();
                        let clearness = if sky > 50. {
                            refs.iter().copied().map(ac).sum::<f64>() / sky
                        } else {
                            1.
                        };
                        let factor = fitted["regimes"][response::regime(clearness)]
                            .as_f64()
                            .unwrap_or(1.);
                        for (j, p) in weather.iter_mut().enumerate() {
                            p.ac[i] = clip_paco(ac(j) * factor, c.planes[j].inverter_paco);
                            p.dc[i] = mix.iter().map(|(m, w)| m[j].dc[i] * w).sum::<f64>() * factor;
                        }
                    }
                }
            }
            limit(&mut weather, i, c.capacity);
        }
        Ok(Long {
            solar,
            weather,
            members,
        })
    }

    fn short_candidates(&self, observed: &Observations, long: &Long) -> Result<Short> {
        let c = self.c;
        let refs = c.indices(&c.references);
        let times = &self.physical.index;
        let positions = crate::series::positions(times)?;
        let history: Vec<_> = observed
            .iter()
            .map(|(&time, r)| {
                let value = |curves: &[Curve]| {
                    positions
                        .get(&time)
                        .map_or(f64::NAN, |&i| total(curves, &refs, i))
                };
                ReferenceRow {
                    time,
                    calibrated_power: value(&self.base),
                    clear_sky_power: value(&self.clear),
                    measured_power: r.reference.unwrap_or(f64::NAN),
                    available_at: r.available,
                    eligible: r.reference.is_some(),
                }
            })
            .collect();
        let series = |curves: &[Curve], indices: &[usize]| Series {
            index: self.future.iter().map(|&i| times[i]).collect(),
            values: self
                .future
                .iter()
                .map(|&i| total(curves, indices, i))
                .collect(),
        };
        let features = trend::local_trend_features(
            &history,
            &series(&self.base, &refs),
            &series(&self.clear, &refs),
            self.issue,
            15,
        )?;
        let mut model = LocalPVTrendModel {
            scale_features: true,
            ..Default::default()
        };
        for (lead, coef) in self.models["coefficients"]
            .as_object()
            .into_iter()
            .flatten()
        {
            model.coefficients.insert(
                lead.parse()
                    .map_err(|_| Error::port("Invalid trend lead"))?,
                learning::vector(coef)?,
            );
        }
        let mut candidates = [self.base.clone(), self.base.clone(), self.base.clone()];
        let mut chosen = self.base.clone();
        let mut active = vec![false; times.len()];
        for (group, keys) in &c.groups {
            let indices = c.indices(keys);
            let base = series(&self.base, &indices);
            let sky = series(&self.clear, &indices);
            let local = if c.nowcast {
                apply_local_nowcast(
                    &base,
                    &sky,
                    &history,
                    self.issue,
                    &NowcastOptions::default(),
                )?
            } else {
                base.values.clone()
            };
            let trend = if c.nowcast && c.trend {
                model.predict(
                    &base,
                    &sky,
                    &features,
                    self.issue,
                    &Series::new(base.index.clone(), local.clone())?,
                    0.,
                )?
            } else {
                local.clone()
            };
            let mode = if !c.nowcast
                || c.learning
                    .iter()
                    .any(|p| keys.contains(&p.key) && p.disabled())
            {
                "calibrated"
            } else if c.mode == "trend" && !c.trend {
                "local"
            } else {
                &c.mode
            };
            for (pos, &i) in self.future.iter().enumerate() {
                let lead = seconds(times[i] - self.issue.us) / 60.;
                let short = choose_correction(lead, &self.models["selection"][group], mode);
                for &j in &indices {
                    let share = self.clear[j].ac[i] / sky.values[pos];
                    let share = if share.is_nan() { 0. } else { share };
                    for (curves, value) in candidates[1..].iter_mut().zip([local[pos], trend[pos]])
                    {
                        let delta = (value - base.values[pos]) * share;
                        curves[j].ac[i] =
                            clip_paco(self.base[j].ac[i] + delta, c.planes[j].inverter_paco);
                        curves[j].dc[i] = np::maximum(
                            0.,
                            self.base[j].dc[i] + delta / c.settings.inverter_efficiency,
                        );
                    }
                    let method = lead_bucket(lead)
                        .and_then(|b| self.responses["selection"][group][b]["method"].as_str());
                    let source = match method {
                        Some("solar") if c.solar => {
                            active[i] = true;
                            &long.solar
                        }
                        Some("weather") if c.weather => {
                            active[i] = true;
                            &long.weather
                        }
                        _ => &candidates[short],
                    };
                    chosen[j].ac[i] = source[j].ac[i];
                    chosen[j].dc[i] = source[j].dc[i];
                }
            }
        }
        for &i in &self.future {
            for curves in &mut candidates {
                limit(curves, i, c.capacity)
            }
            limit(&mut chosen, i, c.capacity)
        }
        Ok(Short {
            candidates,
            chosen,
            features,
            active,
        })
    }
}
struct Short {
    candidates: [Vec<Curve>; 3],
    chosen: Vec<Curve>,
    features: Features,
    active: Vec<bool>,
}

impl Run<'_> {
    fn publish(
        &self,
        sequence: &mut DataSequence,
        status: &Value,
        short: &Short,
        long: &Long,
        digest: &str,
    ) -> Result<Snapshots> {
        let c = self.c;
        let refs = c.indices(&c.references);
        let all: Vec<_> = (0..c.keys.len()).collect();
        let samples = self.models["training_counts"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(_, n)| n.as_i64())
            .min()
            .unwrap_or_default();
        let days = self.responses["selection"]
            .as_object()
            .into_iter()
            .flatten()
            .flat_map(|(_, g)| g.as_object().into_iter().flatten())
            .filter_map(|(_, m)| m["days"].as_i64())
            .min()
            .unwrap_or_default();
        let mut snapshots = Snapshots::default();
        for (pos, &i) in self.future.iter().enumerate() {
            let time = self.physical.index[i];
            let [base, local, trend] = &short.candidates;
            let raw = total(&self.physical.raw, &all, i);
            let calibrated = total(base, &all, i);
            let power = total(&short.chosen, &all, i);
            let dc = short
                .chosen
                .iter()
                .map(|p| p.dc[i])
                .filter(|v| !v.is_nan())
                .sum::<f64>();
            let reference = total(&short.chosen, &refs, i);
            let solar = total(&long.solar, &all, i);
            let weather = total(&long.weather, &all, i);
            let mut groups = json!({});
            for (name, keys) in &c.groups {
                let indices = c.indices(keys);
                groups[name] = json!({
                    "calibrated": total(base,&indices,i),
                    "local": total(local,&indices,i),
                    "trend": total(trend,&indices,i),
                    "selected": total(&short.chosen,&indices,i)
                });
            }
            let mut planes = json!({});
            let mut plane_raw = json!({});
            for (j, k) in c.keys.iter().enumerate() {
                plane_raw[k] = json!(self.physical.raw[j].ac[i]);
                planes[k] = json!({
                    "calibrated": base[j].ac[i],
                    "solar": long.solar[j].ac[i],
                    "weather": long.weather[j].ac[i],
                    "sky": self.clear[j].ac[i]
                });
            }
            if let Some(k) = &c.total {
                planes[k] = json!({"calibrated":calibrated,"solar":solar,"weather":weather,"sky":total(&self.clear,&all,i)})
            }
            let mut members = json!({});
            for (name, curves) in &long.members {
                for (j, k) in c.keys.iter().enumerate() {
                    members[name][k] = json!(curves[j].ac[i])
                }
                if let Some(k) = &c.total {
                    members[name][k] = json!(total(curves, &all, i))
                }
            }
            let mut features = Value::Null;
            let row = &short.features.rows[pos];
            if !row.values[1].is_nan() {
                for (key, value) in FEATURES.iter().zip(row.values) {
                    features[*key] = json!(value)
                }
                features["feature_available_at"] = json!(row.available_at.map(|t| isoformat(t, 0)));
            }
            snapshots.short.push((
                time,
                json!({
                    "plant_raw_w": raw,
                    "plant_calibrated_w": calibrated,
                    "plant_local_w": total(local,&all,i),
                    "plant_adaptive_w": power,
                    "reference_raw_w": total(&self.physical.raw,&refs,i),
                    "reference_calibrated_w": total(&self.base,&refs,i),
                    "reference_local_w": total(local,&refs,i),
                    "reference_adaptive_w": reference,
                    "reference_sky_w": total(&self.clear,&refs,i),
                    "plane_raw": plane_raw,
                    "plant_solar_w": solar,
                    "plant_weather_w": weather,
                    "algorithm_version": 2,
                    "groups": groups,
                    "features": features
                }),
            ));
            snapshots.long.push((
                time,
                json!({
                    "planes": planes,
                    "members": members,
                    "weather_digest": digest,
                    "response_version": response::RESPONSE_VERSION
                }),
            ));
            let round = |x| py::round_digits(x, 1);
            let values = [
                round(power),
                round(dc),
                round(raw),
                round(calibrated),
                round(power - calibrated),
                round(reference),
                status["training_days"].as_f64().unwrap_or_default(),
                samples as f64,
                status["state_code"].as_f64().unwrap_or_default(),
                self.physical.weight[i],
                solar,
                weather,
                days as f64,
                f64::from(short.active[i]),
            ];
            // All forecasts and diagnostics are complete here. What is left is arithmetic on
            // equally long curves, so only the record store can fail, as in upstream's loop.
            sequence.update_value(
                &datetime_utc(time)?,
                FIELDS
                    .into_iter()
                    .zip(values)
                    .map(|(k, v)| (k.into(), Py::Float(v)))
                    .collect(),
            )?;
        }
        Ok(snapshots)
    }
}

#[derive(Default)]
struct Snapshots {
    short: Vec<(Us, Value)>,
    long: Vec<(Us, Value)>,
}

/// Update a sequence and its learning store. Return the new update time, or None
/// for weather failures covered by a usable previous forecast.
pub fn update(
    sequence: &mut DataSequence,
    inputs: &AdaptiveInputs<'_>,
    transport: &dyn Transport,
) -> Result<Option<Us>> {
    let live = LiveInputs {
        issue_us: now_us(),
        config: inputs.config,
        ems_start: inputs.ems_start,
        store: inputs.store,
        measurements: inputs.measurements,
    };
    update_with(
        sequence,
        &live,
        || {
            if let Some(cached) = inputs.cached.filter(|_| !inputs.force_update) {
                Ok(Cow::Borrowed(cached))
            } else {
                weather::request(inputs.config, inputs.hours, transport).map(Cow::Owned)
            }
        },
        || Ok(inputs.linke),
    )
}

/// State captured at the start of an enabled adaptive run.
pub struct LiveInputs<'a> {
    /// Issue time, also the cutoff for new observations.
    pub issue_us: Us,
    /// Validated settings and measurement channels.
    pub config: &'a Config,
    /// Start of the energy management run.
    pub ems_start: Us,
    /// Archive associated with this output directory and database.
    pub store: &'a RefCell<Store>,
    /// Ordinary measurement records for the last three hours.
    pub measurements: &'a [Sample],
}

/// Sync measurements before accessing weather and solar data. A failure of
/// either source preserves an earlier usable curve, as in _update_data.
pub fn update_with<'a>(
    sequence: &mut DataSequence,
    inputs: &LiveInputs<'_>,
    request: impl FnOnce() -> Result<Cow<'a, Py>>,
    sky: impl FnOnce() -> Result<[u8; 12]>,
) -> Result<Option<Us>> {
    let c = inputs.config;
    let issue = Stamp::new(inputs.issue_us, c.zone.clone());
    let mut store = inputs
        .store
        .try_borrow_mut()
        .map_err(|_| Error::runtime("PV archive is busy"))?;
    sync(&mut store, c, inputs.measurements, issue.us)?;
    let profiles = store.metadata("profiles", None)?;
    let sig = c.signature(&profiles)?;
    let fetch = || {
        let input = Input::receive(request()?.as_ref(), now_us(), &mut store)?;
        let frame = input
            .weather_frame(c, now_us(), None)?
            .ok_or_else(|| Error::value("Missing weather frame"))?;
        let linke = sky()?;
        let physical = input.physical_frames(c, &frame, &linke, &profiles)?;
        let future: Vec<_> = physical
            .index
            .iter()
            .enumerate()
            .filter_map(|(i, &t)| (t >= floor(issue.us, QUARTER)).then_some(i))
            .collect();
        if future
            .iter()
            .any(|&i| physical.raw.iter().any(|p| !p.ac[i].is_finite()))
        {
            return Err(Error::value("Future daylight radiation has gaps."));
        }
        Ok((input, physical, future, linke))
    };
    let (input, physical, future, linke) = match fetch() {
        Ok(value) => value,
        Err(_) if usable(sequence, inputs.ems_start)? => {
            eos_log::warning!(
                MODULE,
                "Adaptive PV weather update failed; preserving usable previous forecast."
            );
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let models = learning::models(&mut store, c, &sig, &issue)?;
    let responses = learning::responses(&mut store, c, &sig, &issue, &models)?;
    let observed = learning::measurements(&mut store, c, issue.us, 2)?;
    store.resolve(&sig, &observed, issue.us)?;
    let base = calibrate(c, &physical.index, &physical.raw, &models["gains"])?;
    let clear = calibrate(c, &physical.index, &physical.sky, &models["gains"])?;
    let run = Run {
        c,
        issue: &issue,
        physical: &physical,
        base,
        clear,
        models: &models,
        responses: &responses,
        future,
    };
    let long = run.long_candidates(&input, &linke, &profiles)?;
    let short = run.short_candidates(&observed, &long)?;
    let night = run
        .future
        .first()
        .is_some_and(|&i| physical.elevation[i] <= 0.);
    let status = diagnostics(&mut store, c, &sig, &issue, &models, &observed, night)?;
    let snapshots = run.publish(sequence, &status, &short, &long, &input.digest)?;
    store.remember(&sig, now_us(), &snapshots.short, &c.zone)?;
    store.remember_long(&sig, now_us(), &snapshots.long)?;
    eos_log::info!(
        MODULE,
        "Adaptive PV: {}; {} training days; {} trained leads",
        status["state"].as_str().unwrap_or_default(),
        status["training_days"],
        status["trained_leads"]
    );
    Ok(Some(issue.us))
}
