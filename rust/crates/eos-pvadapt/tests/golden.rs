//! Replay parity/targets/pvadapt.py, including every provider and archive field.

use eos_data::{sequence::DataSequence, timestamp::instant_us};
use eos_parity::{Call, Case, Exempt, Report, Tolerance, Value as Golden};
use eos_pvadapt::{
    error::Result,
    model::*,
    provider::*,
    quality::*,
    response::*,
    series::Series,
    settings::Config,
    store::{Sample, Store},
    time::*,
    trend::*,
    weather::request,
};
use eos_pydantic::value::Value as Py;
use eos_requests::Fixtures;
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::BTreeMap};

const NOW: Us = 1774951200 * SECOND;
fn issue() -> Stamp {
    Stamp::new(NOW, Zone::new("Europe/Berlin").unwrap())
}
fn arg(c: &Call, name: &str) -> i64 {
    c.arg(name).unwrap().as_i64().unwrap()
}
fn flag(c: &Call, name: &str) -> bool {
    c.arg(name).unwrap().as_bool().unwrap()
}

fn split(v: &mut Value, numbers: &mut Vec<f64>) {
    match v {
        Value::Array(a) => {
            for item in a {
                split(item, numbers)
            }
        }
        Value::Object(o) => {
            for item in o.values_mut() {
                split(item, numbers)
            }
        }
        Value::Number(n) if n.is_f64() => {
            numbers.push(n.as_f64().unwrap());
            *v = json!("#")
        }
        _ => (),
    }
}

fn replay(name: &str, run: fn(&Call) -> Result<Value>) {
    let mut report = Report::new();
    for c in &Case::load(name).unwrap().own_messages(&[]).unwrap().calls {
        match run(c) {
            Err(e) => report.add(c.compare_raised(&e)),
            Ok(mut actual) => {
                let mut numbers = Vec::new();
                split(&mut actual, &mut numbers);
                let result = Golden::map([
                    ("structure", Golden::from(actual.to_string())),
                    ("numbers", Golden::list(numbers)),
                ]);
                // Learned ratios and power (W) differed by up to 4.51e-13 relative.
                // Keep transaction values and the direct nowcast bit-identical.
                report.add(match name {
                    "pvadapt/transactions" | "pvadapt/nowcast" => c.compare_result(result),
                    _ => c.compare_result_close(
                        result,
                        &Tolerance::tighter(Exempt::AdaptivePv, 1e-10),
                    ),
                });
            }
        }
    }
    report.finish()
}

#[test]
fn buckets() {
    let mut report = Report::new();
    for c in &Case::load("pvadapt/lead_bucket").unwrap().calls {
        report.add(
            c.compare_result(
                lead_bucket(c.arg("minutes").unwrap().as_f64().unwrap())
                    .map_or(Golden::Null, Golden::from),
            ),
        );
    }
    for c in &Case::load("pvadapt/regime").unwrap().calls {
        report.add(c.compare_result(regime(c.arg("clearness").unwrap().as_f64().unwrap())));
    }
    report.finish()
}

#[test]
fn calibration() {
    replay("pvadapt/calibration", |c| {
        let v = arg(c, "variant");
        let step = arg(c, "step");
        let start = NOW - 10 * HOUR - 7 * DAY;
        let mut history: Vec<_> = (0..(NOW - start) / (step * MINUTE))
            .map(|i| {
                let time = start + i * step * MINUTE;
                let raw = 75. + (i * 37 % 800) as f64;
                let day = i * step / 1440;
                // Low output on three of the days and little sun on one of them.
                let raw = if v >= 7 && day == 5 { raw / 10. } else { raw };
                let actual = if v >= 7 && matches!(day, 2 | 3 | 5) {
                    raw * 0.3
                } else if v == 2 && (120..217).contains(&i) {
                    f64::NAN
                } else {
                    raw * (0.6 + (i % 17) as f64 / 30.)
                };
                let available_at = if v == 1 && i % 37 == 0 {
                    None
                } else if v == 3 && (20..40).contains(&i) {
                    Some(NOW + QUARTER)
                } else {
                    Some(time + QUARTER)
                };
                TrainingRow {
                    time: time + if v == 6 { MINUTE } else { 0 },
                    raw_power: raw,
                    measured_power: actual,
                    available_at,
                }
            })
            .collect();
        let raw = Series::new(
            history[..32].iter().map(|r| r.time).collect(),
            history[..32].iter().map(|r| r.raw_power).collect(),
        )?;
        if v == 4 {
            history.push(history[0])
        }
        if v == 5 {
            history.clear()
        }
        let mut model = AdaptivePVModel {
            interval_minutes: step,
            allow_partial_days: v == 1,
            outage_threshold: if v == 8 { 0. } else { 0.55 },
            min_days: if v == 9 { 7 } else { 4 },
            ..Default::default()
        };
        model.fit(&history, NOW)?;
        Ok(json!([
            model.gain,
            model.trained_days,
            model.shape,
            model.predict(&raw, 630., step)?
        ]))
    })
}

#[test]
fn request_days() {
    let case = Case::load("pvadapt/request_days").unwrap();
    let mut report = Report::new();
    for c in &case.calls {
        let adaptive = json!({"weather_models": ["icon_seamless"], "forecast_days": c.arg("days").unwrap().as_i64().ok()});
        let value = |data: Value| eos_coremodel::pyjson::loads(&data.to_string()).unwrap();
        let config = Config::from_dumps(
            50.,
            10.,
            "Europe/Berlin",
            &value(adaptive),
            &[value(json!({"measurement_key": "micro", "peakpower": 1.}))],
            &value(json!({})),
        )
        .unwrap();
        let transport = Fixtures::new(vec![]);
        assert!(request(&config, arg(c, "hours"), &transport).is_err());
        let url = transport.outgoing().remove(0);
        let number = |name: &str| {
            let rest = url.split_once(&format!("{name}=")).unwrap().1;
            Golden::Int(rest.split('&').next().unwrap().parse().unwrap())
        };
        report.add(c.compare_result(Golden::list([number("forecast_days"), number("past_days")])));
    }
    report.finish();
}

#[test]
fn nowcast() {
    replay("pvadapt/nowcast", |c| {
        let v = arg(c, "variant");
        let interval = arg(c, "interval");
        let mut issue = issue();
        if v == 8 {
            issue.us += 11 * HOUR + 30 * MINUTE
        }
        let mut history: Vec<_> = (0..4)
            .map(|i| {
                let t = issue.us - (4 - i as i64) * interval * MINUTE;
                ReferenceRow {
                    time: t - if v == 6 { HOUR } else { 0 },
                    calibrated_power: [210., 260., 240., 410.][i],
                    clear_sky_power: if v == 3 && i == 3 { 149. } else { 750. },
                    measured_power: match (v, i) {
                        (5, 3) => f64::NAN,
                        (9, 3) => -1.,
                        _ => [240., 320., 280., 580.][i],
                    },
                    available_at: if v == 2 && i == 2 {
                        None
                    } else {
                        Some(t + interval * MINUTE)
                    },
                    eligible: v != 1 || i != 3,
                }
            })
            .collect();
        if v == 4 {
            history.truncate(1)
        }
        if v == 7 {
            history.push(history[3])
        }
        let raw = Series::new(
            (0..11).map(|i| issue.us + (i - 1) * QUARTER).collect(),
            (0..11).map(|i| 300. + i as f64 * 17.).collect(),
        )?;
        let mut sky = Series::constant(&raw.index, 810.);
        if v == 10 {
            sky.values[3] = f64::NAN
        }
        let local = apply_local_nowcast(
            &raw,
            &sky,
            &history,
            &issue,
            &NowcastOptions {
                reference_interval_minutes: interval,
                ..Default::default()
            },
        )?;
        let features = local_trend_features(&history, &raw, &sky, &issue, interval)?;
        let model = LocalPVTrendModel {
            coefficients: (0..=8)
                .map(|i| (i * 15, (0..8).map(|j| j as f64 * 0.07).collect()))
                .collect(),
            ..Default::default()
        };
        let predicted = model.predict(
            &raw,
            &sky,
            &features,
            &issue,
            &Series::new(raw.index.clone(), local.clone())?,
            600.,
        )?;
        let rows: Vec<_> = features
            .rows
            .iter()
            .map(|r| {
                let mut item =
                    json!({"feature_available_at":r.available_at.map(|t|isoformat(t,0))});
                for (name, value) in FEATURES.iter().zip(r.values) {
                    item[*name] = json!(value)
                }
                item
            })
            .collect();
        Ok(json!([local, rows, predicted]))
    })
}

#[test]
fn trend() {
    replay("pvadapt/train_trend", |c| {
        let mut model = LocalPVTrendModel {
            scale_features: flag(c, "scaled"),
            use_trend: flag(c, "enabled"),
            ..Default::default()
        };
        let samples: Vec<_> = (0..arg(c, "size"))
            .map(|i| {
                let time = NOW - (1 + i % 6) * DAY + QUARTER * (i / 6);
                let issue = time - QUARTER;
                TrendSample {
                    issue,
                    time,
                    lead_minutes: 15.,
                    feature_available_at: Some(if i % 19 == 0 { time } else { issue }),
                    target_available_at: Some(if i % 23 == 0 {
                        NOW + QUARTER
                    } else {
                        time + QUARTER
                    }),
                    target_residual: (i % 21 - 10) as f64 / 13.,
                    reference_sky_w: 750. + i as f64,
                    features: std::array::from_fn(|j| {
                        ((i * i + 13 * j as i64 * i + 3 * j as i64) % 97 - 45) as f64 / 100.
                    }),
                }
            })
            .collect();
        model.fit(&samples, NOW)?;
        Ok(json!([model.training_counts, model.coefficients]))
    })
}

#[test]
fn solar() {
    replay("pvadapt/solar", |c| {
        let days = arg(c, "days");
        let late = flag(c, "late");
        let samples: Vec<_> = (0..days * 32)
            .map(|i| {
                let time = NOW - (i / 32 + 1) * DAY + QUARTER * (i % 32 - 16);
                SolarSample {
                    time,
                    base: 150. + i as f64,
                    actual: 190. + (i % 31) as f64 * 6.,
                    common: 0.8 + (i % 7) as f64 / 20.,
                    available: Some(if late && i % 4 == 0 {
                        NOW + QUARTER
                    } else {
                        time + QUARTER
                    }),
                }
            })
            .collect();
        let model = fit_solar_response(&samples, &issue(), 50., 10., 3)?;
        let basis = solar_basis(
            &samples[..4].iter().map(|r| r.time).collect::<Vec<_>>(),
            50.,
            10.,
        )?;
        Ok(json!([model, solar_factors(&basis, &model)?]))
    })
}

#[test]
fn selection() {
    replay("pvadapt/validation", |c| {
        let v = arg(c, "variant");
        let issue = issue();
        let mut observed = Observations::new();
        let mut short = Vec::new();
        let mut pairs = PairedRows::default();
        let keys = vec!["p".into()];
        for d in 0..arg(c, "days") {
            for slot in 0..12 {
                let target = NOW - (d + 1) * DAY + slot * QUARTER;
                let t = milliseconds(target);
                let actual = 200. + slot as f64 * 60.;
                let r = Reading {
                    power: actual,
                    available: Some(if v == 1 && slot == 0 {
                        NOW + QUARTER
                    } else {
                        target + QUARTER
                    }),
                    eligible: v != 2 || d != 0,
                };
                observed.insert(
                    target,
                    Observation {
                        readings: BTreeMap::from([("p".into(), r)]),
                        ..Default::default()
                    },
                );
                short.push(json!({"issue_ms":t-600000,"target_ms":t,"lead_minutes":10.,"groups":{"g":{"calibrated":actual+60.,"local":actual+20.,"trend":actual+10.}}}));
                for lead in [180, 240, 900, 2160] {
                    let row = json!({"target_ms":t,"issued_ms":t-lead*60000,"response_version":if v==3 {1}else{2},"planes":{"p":{"calibrated":actual+80.,"solar":actual+20.+d as f64,"weather":actual+if lead==180{90.}else{8.},"sky":1000.}},"members":{"a":{"p":actual+10.},"b":{"p":actual+10.5},"c":{"p":actual-50.}}});
                    pairs.add(pair_row(&row, &observed, &keys, &issue, Some(2))?);
                }
            }
        }
        let selected = select_corrections(
            &short,
            &observed,
            &Groups::from([("g".into(), keys)]),
            &issue,
            None,
            Validation::default(),
        )?;
        Ok(json!([
            selected,
            fit_weather_response(pairs.rows(), 3, 32),
            select_responses(pairs.rows(), Validation::default())
        ]))
    })
}

fn samples(store: &mut Store, end: Us) -> Result<Vec<Value>> {
    Ok(store.samples("p",NOW,end)?.iter().map(|r|json!({"key":"p","time_ms":r.time_ms,"value":r.value,"quality":r.quality,"available_ms":r.available_ms})).collect())
}
#[test]
fn transactions() {
    replay("pvadapt/transactions", |c| {
        let v = arg(c, "variant");
        let mut s = Store::open(None)?;
        let zone = issue().zone;
        let mut point = Sample {
            key: "p".into(),
            time: NOW,
            value: Some(125.),
            quality: "measured".into(),
        };
        s.import_samples(
            std::slice::from_ref(&point),
            if v == 1 { NOW - QUARTER } else { NOW },
        )?;
        s.import_samples(std::slice::from_ref(&point), NOW + QUARTER)?;
        let first = samples(&mut s, NOW)?;
        if v == 2 {
            point.value = Some(300.);
            s.import_samples(&[point], NOW + QUARTER)?;
        }
        let target = NOW + QUARTER;
        for lead in [780, 15, 12, 8, 7, 5, 0] {
            let time = target - lead * MINUTE;
            let rows = [(target, json!({"plant_raw_w":lead as f64,"features":null}))];
            s.remember("s", time, &rows, &zone)?;
            s.remember_long("s", time, &rows)?;
        }
        let obs = Observation {
            actual: if v == 3 { None } else { Some(800.) },
            reference: Some(430.),
            available: Some(target + QUARTER),
            ..Default::default()
        };
        s.resolve(
            "s",
            &BTreeMap::from([(target, obs)]),
            if v == 4 { target } else { target + QUARTER },
        )?;
        let end = NOW + DAY;
        if v == 5 {
            s.prune(end, 0)?
        }
        let mut long = Vec::new();
        s.iter_long_rows("s", NOW, end, |r| {
            long.push(r);
            Ok(())
        })?;
        Ok(json!([
            first,
            samples(&mut s, NOW)?,
            samples(&mut s, NOW + QUARTER)?,
            s.counts()?,
            s.latest(0)?,
            s.comparisons("s", 0, milliseconds(end), 2000, 0)?,
            long,
            s.daily_metrics("s", NOW, end, &zone)?
        ]))
    })
}

#[test]
fn provider() {
    replay("pvadapt/update_data", |call| {
        let ctx = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(NOW));
        with_context(ctx, || {
            let text = |k| call.arg(k).unwrap().as_str().unwrap();
            let Py::Dict(d) = eos_coremodel::pyjson::loads(text("settings")).unwrap() else {
                panic!()
            };
            let Some(Py::List(planes)) = d.get_str("planes") else {
                panic!()
            };
            let config = Config::from_dumps(
                50.,
                10.,
                "Europe/Berlin",
                d.get_str("adaptive").unwrap(),
                planes,
                d.get_str("channels").unwrap(),
            )?;
            let fixture = Fixtures::from_json(&format!("[{}]", text("fixture"))).unwrap();
            let readings: Vec<(String, String, f64)> =
                serde_json::from_str(text("samples")).unwrap();
            let points = readings
                .into_iter()
                .map(|(time, key, value)| Sample {
                    time: parse_instant(&time).unwrap(),
                    key,
                    value: Some(value),
                    quality: "measured".into(),
                })
                .collect::<Vec<_>>();
            let store = RefCell::new(Store::open(None)?);
            if matches!(
                text("history"),
                "trained" | "outage" | "failed" | "unfiltered"
            ) {
                seed_history(
                    &mut store.borrow_mut(),
                    &config.signature(&Value::Null)?,
                    text("history") == "outage",
                    matches!(text("history"), "failed" | "unfiltered"),
                )?;
            }
            let mut seq = DataSequence::new(record_class(), PROVIDER_ID);
            let inputs = AdaptiveInputs {
                config: &config,
                ems_start: NOW,
                hours: 48,
                linke: [72, 74, 85, 88, 90, 90, 85, 91, 85, 71, 68, 71],
                store: &store,
                measurements: &points,
                cached: None,
                force_update: true,
            };
            let (updated, first) =
                eos_log::capture(eos_log::Level::Info, || update(&mut seq, &inputs, &fixture));
            assert_eq!(updated?, Some(NOW));
            let class = seq.record_class().clone();
            let mut records = Vec::new();
            for record in seq.records()? {
                let mut values = json!({});
                for key in FIELDS {
                    let Py::Float(x) = class.get(record, key)? else {
                        panic!("missing {key}")
                    };
                    values[key] = json!(x);
                }
                records.push(json!([
                    milliseconds(instant_us(record.date_time().unwrap())?),
                    values
                ]));
            }
            // Failed refresh preserves records and the update time.
            let failed=Fixtures::from_json(r#"[{"method":"GET","url":"https://api.open-meteo.com/v1/forecast","error":"connection"}]"#).unwrap();
            let (updated, second) =
                eos_log::capture(eos_log::Level::Info, || update(&mut seq, &inputs, &failed));
            assert_eq!(updated?, None);
            let messages: Vec<_> = [first, second]
                .concat()
                .into_iter()
                .map(|e| json!([e.level.name(), e.module, e.message]))
                .collect();
            assert_eq!(seq.len(), records.len());
            let mut s = store.borrow_mut();
            let mut long = Vec::new();
            s.iter_long_rows(&config.signature(&Value::Null)?, NOW, NOW + DAY, |r| {
                long.push(r);
                Ok(())
            })?;
            Ok(json!([
                records,
                s.metadata("status", None)?,
                s.latest(milliseconds(NOW))?,
                long,
                s.counts()?,
                s.metadata("daily_models", None)?["fit_parameters"],
                messages
            ]))
        })
    })
}

fn seed_history(s: &mut Store, sig: &str, outage: bool, failed: bool) -> Result<()> {
    let zone = issue().zone;
    let end = zone.normalize(NOW)?;
    let start = zone.add_days(end, -5)?;
    let mut points = Vec::new();
    for i in 0..(end - start) / QUARTER {
        let t = start + i * QUARTER;
        let power = 250. + (i % 53) as f64;
        if !(outage && (110..116).contains(&i)) {
            for minute in [0, 5, 10] {
                points.push(Sample {
                    key: "micro".into(),
                    time: t + minute * MINUTE,
                    value: Some(if failed && (110..206).contains(&i) {
                        power * 0.1
                    } else {
                        power
                    }),
                    quality: "measured".into(),
                })
            }
        }
        let mut features = json!({"feature_available_at":isoformat(t-QUARTER,0)});
        for (j, key) in FEATURES.iter().enumerate() {
            features[*key] = json!(((i * (j as i64 + 1)) % 17 - 8) as f64 / 30.)
        }
        let row = [(
            t,
            json!({"plant_raw_w":power+50.,"plant_calibrated_w":power+30.,"plant_local_w":power+14.,"plant_adaptive_w":power+7.,
            "reference_raw_w":power+50.,"reference_calibrated_w":power+30.,"reference_local_w":power+14.,"reference_adaptive_w":power+7.,
            "reference_sky_w":700.,"plane_raw":{"micro":power+50.},"algorithm_version":2,"features":features}),
        )];
        s.remember(sig, t - 25 * HOUR, &row, &zone)?;
        s.remember(sig, t - QUARTER, &row, &zone)?;
        let long = json!({"planes":{"micro":{"calibrated":power+30.,"solar":power+14.,"weather":power+7.,"sky":700.}},"members":{"icon_seamless":{"micro":power+15.}},"response_version":2});
        s.remember_long(sig, t - 4 * HOUR, &[(t, long)])?;
    }
    points.push(Sample {
        key: "micro".into(),
        time: end,
        value: Some(250.),
        quality: "measured".into(),
    });
    s.import_samples(&points, NOW)?;
    Ok(())
}

#[test]
fn models_refit_and_reset_preserve_measurements_and_forecast_history() -> Result<()> {
    use eos_pvadapt::learning::{model_status, retrain};
    let value = |data: Value| eos_coremodel::pyjson::loads(&data.to_string()).unwrap();
    let config = Config::from_dumps(
        50.,
        10.,
        "Europe/Berlin",
        &value(json!({"weather_models":["icon_seamless"],"min_training_days":3})),
        &[value(json!({"measurement_key":"micro","peakpower":1.}))],
        &value(
            json!({"micro":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":600}}),
        ),
    )?;
    let mut store = Store::open(None)?;
    let sig = config.signature(&Value::Null)?;
    seed_history(&mut store, &sig, false, false)?;
    let before = store.counts()?;
    retrain(&mut store, &config, NOW + MINUTE)?;
    let first = model_status(&mut store, &config)?;
    assert_eq!(first["trained"], true);
    retrain(&mut store, &config, NOW + 2 * MINUTE)?;
    let second = model_status(&mut store, &config)?;
    assert_ne!(first["fitted_at"], second["fitted_at"]);
    assert!(retrain(&mut store, &config, NOW + 90 * DAY).is_err());
    assert_eq!(model_status(&mut store, &config)?, second);
    store.reset_models()?;
    assert_eq!(model_status(&mut store, &config)?["trained"], false);
    assert_eq!(store.counts()?, before);
    retrain(&mut store, &config, NOW + 3 * MINUTE)?;
    assert_eq!(model_status(&mut store, &config)?["trained"], true);
    Ok(())
}
