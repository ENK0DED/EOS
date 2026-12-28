//! Golden cases use the same fixed forecast seam as the Python provider test.
use super::*;
use crate::{cache::DataCache, cal::*, core::*, data, engine::Calibration, frame::Frame};
use eos_parity::{Array, Case, Error, Report, Value as G};
use eos_pricefeed::elecpriceabc::{State, record_class};
use eos_providersettings::prediction::{elecpriceenergycharts::*, elecpricesmard::*};
use eos_pydantic::{model::model_validate_json, value::Value};
use eos_requests::Fixtures;
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    datetimeutil::Input,
    tzdb::TzSource,
};
use std::{cell::RefCell, fs, os::unix::fs::PermissionsExt};

fn clock(us: i64) -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(us))
}
fn folder(name: &str) -> DataCache {
    let dir = std::env::temp_dir().join(format!("eos-residualload-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    DataCache::new(dir)
}
fn rows(v: &[Vec<f64>]) -> G {
    G::list(v.iter().map(|row| G::list(row.iter().copied())))
}
#[test]
fn market_day() -> std::result::Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("residualload/market_day")?.calls {
        let d = Day::parse(call.arg("day")?.as_str()?).unwrap();
        let gap = call.arg("gap")?.as_i64()?;
        let idx = local_day_hours(d);
        let f = calendar_features(&idx);
        let raw = Series::new(
            (0..idx.len() * 4)
                .map(|i| idx[0] + i as i64 * HOUR / 4)
                .collect(),
            (0..idx.len() * 4)
                .map(|i| {
                    if i as i64 == gap {
                        f64::NAN
                    } else {
                        i as f64 / 1e6
                    }
                })
                .collect(),
        );
        let known = known_hourly_ct(&raw);
        let complete = last_complete_local_day(&known);
        report.add(call.compare_result(G::list([
            G::list(idx.iter().copied()),
            G::Int(issue_time(d)),
            G::list(price_available_at(&idx)),
            G::list(measurement_available_at(&idx)),
            G::list(weather_available_at(&idx, 3)),
            G::list((0..idx.len()).map(|i| {
                G::list([
                    f.hour[i] as f64,
                    f.dow[i] as f64,
                    f.holiday[i],
                    f.doy_sin[i],
                    f.doy_cos[i],
                ])
            })),
            G::list(hour_keys(&idx).iter().map(|&(h, n)| G::list([h, n]))),
            G::list(known.index),
            G::list(known.values),
            complete.map_or(G::Null, |d| G::Str(d.iso())),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn anchors() -> std::result::Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("residualload/anchor_forecast")?.calls {
        let day = Day::parse(call.arg("day")?.as_str()?).unwrap();
        let known = call.arg("known")?.as_i64()? as usize;
        let normal = call.arg("normal")?.as_i64()? as usize;
        let threshold = call.arg("split")?.as_bool()?.then_some(50000.0);
        let tomorrow = target_hours_of(day, 1);
        let inputs = Inputs {
            price: Series::new(
                tomorrow[..known].to_vec(),
                (0..known).map(|i| 10.0 + i as f64).collect(),
            ),
            ..Inputs::default()
        };
        let k = build_knowledge(&inputs, day);
        let targets = k.all_target_hours();
        let stage = StageAForecast {
            index: [tomorrow.as_slice(), targets.as_slice()].concat(),
            resid_mw: (0..tomorrow.len())
                .map(|i| if i < normal { 49000.0 } else { 50000.0 })
                .chain((0..targets.len()).map(|i| if i % 2 == 1 { 49000.0 } else { 51000.0 }))
                .collect(),
            n: (1..=5)
                .flat_map(|n| std::iter::repeat_n(n, k.target_hours(n).len()))
                .collect(),
            ..Default::default()
        };
        let base = Series::new(targets.clone(), vec![20.0; targets.len()]);
        let d1 = Series::new(tomorrow.clone(), vec![10.0; tomorrow.len()]);
        let fc = anchor_forecast(&k, &stage, &base, &d1, threshold);
        report.add(call.compare_result(G::list([
            G::list(fc.point.values),
            G::Float(fc.offset),
            G::Int(fc.anchor_hours as i64),
            G::Float(fc.offset_normal.unwrap()),
            G::Int(fc.anchor_hours_normal.unwrap() as i64),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn sources() -> std::result::Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("residualload/sources")?.calls {
        let fixtures = Fixtures::from_json(call.arg("fixtures")?.as_str()?).unwrap();
        let sleeps = RefCell::new(vec![]);
        let wait = |s: f64| sleeps.borrow_mut().push(s as i64);
        let start = Day::parse("2026-11-16").unwrap();
        let result = if call.arg("kind")?.as_str()? == "smard" {
            data::fetch_smard_series(&fixtures, "price_eur_mwh", start.epoch_days() * DAY, &wait)
                .map(|s| {
                    G::list([
                        G::list(
                            s.index
                                .into_iter()
                                .map(|t| if t == data::NAT { G::Null } else { G::Int(t) }),
                        ),
                        G::list(s.values),
                    ])
                })
        } else {
            data::fetch_weather(&fixtures, start, start, &wait).map(|w| {
                G::list(
                    w.into_iter()
                        .map(|(_, f)| G::list([G::list(f.index), rows(&f.columns)])),
                )
            })
        };
        report.add(call.compare_result(G::list([
            result.unwrap_or_else(|e| G::from(e.class)),
            G::list(fixtures.outgoing()),
            G::list(sleeps.into_inner()),
        ])));
    }
    report.finish();
    Ok(())
}

fn fixed(
    _: &mut ResidualLoadEngine,
    day: Day,
    _: &Series,
    _: Day,
) -> crate::Result<(Option<ForecastOutcome>, String)> {
    let index: Vec<_> = TARGET_DAYS
        .into_iter()
        .flat_map(|n| target_hours_of(day, n))
        .collect();
    let mut point = Series::new(
        index.clone(),
        (0..index.len()).map(|i| i as f64 / 7.0 - 1.0).collect(),
    );
    point.values[2] = f64::NAN;
    let forecast = DayForecast {
        day,
        resid_hat: point.clone(),
        point,
        offset: 0.0,
        anchor_hours: 24,
        offset_normal: None,
        anchor_hours_normal: None,
        threshold_mw: None,
        adjustment: None,
    };
    Ok((
        Some(ForecastOutcome {
            forecast,
            model_month: month_start(day),
            quantiles: None,
            uncertainty_reason: Some("no bands".into()),
            calibration: None,
            revision: Json::Null,
        }),
        "ok".into(),
    ))
}

fn run_update(now: i64, hours: i64, fixtures: &Fixtures, model: bool, cache: DataCache) -> G {
    let Value::Model(smard) =
        model_validate_json(&elec_price_smard_common_settings(), "{}", None).unwrap()
    else {
        panic!()
    };
    let Value::Model(energy) = model_validate_json(
        &elec_price_energy_charts_common_settings(&energy_charts_bidding_zones()),
        "{}",
        None,
    )
    .unwrap() else {
        panic!()
    };
    let zone = "Europe/Berlin";
    let start = datetime_in(now, zone).unwrap();
    let mut state = State::default();
    let mut prices = PriceInputs {
        cache: None,
        settings: &smard,
        timezone: zone,
        start: Some(&start),
        hours: Some(hours),
        force_update: false,
        fees: None,
        state: &mut state,
        wait: &|_| {},
    };
    let mut seq = DataSequence::new(record_class(), PROVIDER_ID);
    let path = cache.folder.join("uncertainty.json");
    fs::write(&path, "{}").unwrap();
    let mut engine = ResidualLoadEngine::new(cache, None).unwrap();
    let mut inputs = ResidualLoadInputs {
        prices: &mut prices,
        energy_charts: &energy,
        engine: &mut engine,
    };
    let result = if model {
        base_update(
            &mut seq,
            inputs.prices,
            &energy,
            fixtures,
            &mut Extrapolation::default(),
        )
        .and_then(|_| apply_model(fixed, &mut seq, &mut inputs))
    } else {
        update(&mut seq, &mut inputs, fixtures)
    };
    let error = result.err().map_or(G::Null, |e| G::Str(e.class));
    let class = seq.record_class().clone();
    let records = G::list(seq.records().unwrap().iter().map(|r| {
        let get = |key| match class.get(r, key).unwrap() {
            Value::Float(v) => G::Float(v),
            Value::None => G::Null,
            _ => panic!(),
        };
        G::list([
            G::Int(instant_us(r.date_time().unwrap()).unwrap()),
            get(KEYS.raw),
            get(KEYS.gross),
        ])
    }));
    assert_eq!(path.exists(), model);
    // The recorded result is canonicalized. Check the actual sidecar before
    // parsing it into serde_json's sorted map for the golden comparison.
    let text = fs::read_to_string(path).unwrap_or_else(|_| "{}".into());
    if model {
        let mut rest = text.as_str();
        for key in [
            "provider",
            "unit",
            "issued_at",
            "model_day",
            "model_month",
            "quantile_levels",
            "hours_utc",
            "point",
            "quantiles",
            "reason",
            "model_basis",
            "calibration",
            "revision",
        ] {
            rest = rest
                .split_once(&format!("\"{key}\": "))
                .expect("sidecar field order")
                .1;
        }
    }
    let side: Json = serde_json::from_str(&text).unwrap();
    G::list([
        error,
        G::list(fixtures.outgoing()),
        state
            .highest_orig_datetime
            .map_or(G::Null, |d| G::Int(instant_us(&d).unwrap())),
        records,
        G::Str(side.to_string()),
    ])
}
#[test]
fn provider() -> std::result::Result<(), Error> {
    let mut report = Report::new();
    let cache = folder("provider");
    // The port does not quote the unit of an answer.
    let own = [(
        "ElecPriceResidualLoad: Energy-Charts fallback failed (Unexpected Energy-Charts price unit: EUR / kWh)",
        Some(
            "ElecPriceResidualLoad: Energy-Charts fallback failed (Unexpected Energy-Charts price unit (9 characters))",
        ),
    )];
    for call in &Case::load("residualload/update")?.own_messages(&own)?.calls {
        let fixtures = Fixtures::from_json(call.arg("fixtures")?.as_str()?).unwrap();
        let now = call.arg("now")?.as_i64()? * 1_000_000;
        let hours = call.arg("hours")?.as_i64()?;
        let model = call.arg("model")?.as_bool()?;
        let (result, entries) = eos_log::capture(eos_log::Level::Info, || {
            with_context(clock(now), || {
                run_update(now, hours, &fixtures, model, cache.clone())
            })
        });
        let mut result = result.as_list()?.to_vec();
        result.push(messages(entries));
        report.add(call.compare_result(G::List(result)));
    }
    fs::remove_dir_all(cache.folder).unwrap();
    report.finish();
    Ok(())
}

fn messages(entries: Vec<eos_log::Entry>) -> G {
    G::list(entries.into_iter().map(|e| {
        G::list([
            G::from(e.level.name()),
            G::from(e.module),
            G::Str(e.message),
        ])
    }))
}

fn history(cache: &DataCache, d: Day) -> Calibration {
    let policy = json!({"basis_version":BASIS_VERSION,"window_days":60,"mode":"normalized","outward_only":true});
    fs::write(
        cache
            .folder
            .join(format!("calibration_policy_{BASIS_VERSION}.json")),
        policy.to_string(),
    )
    .unwrap();
    let mut cal = Calibration::load(cache).unwrap();
    let mut records = vec![];
    for age in 6..46 {
        let past = d.plus_days(-age);
        let mut errors = vec![];
        let mut grid = vec![];
        for n in TARGET_DAYS {
            let hours = target_hours_of(past, n);
            let (hour, occ): (Vec<_>, Vec<_>) = hour_keys(&hours).into_iter().unzip();
            let e_r = hour.iter().map(|h| (age * 30 + h * 20) as f64).collect();
            let e_p = vec![age as f64 / 10.0 - n as f64; hours.len()];
            errors.push((
                n.to_string(),
                RecordDay {
                    hour,
                    occ,
                    e_r,
                    e_p,
                },
            ));
            grid.extend(hours.iter().map(|&t| Input::Str(iso_utc(t))));
        }
        records.push((
            past.iso(),
            ErrorRecord {
                day: past.iso(),
                n: errors,
            },
        ));
        let q: Vec<_> = (0..5)
            .map(|i| vec![(i + age % 5) as f64; grid.len()])
            .collect();
        eos_elecprice::calibration::archive_raw(
            &mut cal.raw,
            &q,
            &grid,
            &Input::Str(past.iso()),
            BASIS_VERSION,
            &past.year_month(),
            &Input::Str(iso_utc(issue_time(past))),
            "live",
        )
        .unwrap();
    }
    cache.save_records(&records).unwrap();
    assert_eq!(cache.load_records().unwrap(), records);
    cal
}

fn forecast(d: Day, start: i64, hist: &[f64]) -> G {
    let cache = folder("trained");
    let n = hist.len() / 6;
    let idx: Vec<_> = (0..n).map(|i| start * SECOND + i as i64 * HOUR).collect();
    let smard = Frame::new(
        idx.clone(),
        hist.chunks(n).take(5).map(<[_]>::to_vec).collect(),
    );
    cache.save_frame("smard.rl", &smard).unwrap();
    for k in WEATHER_LEADS {
        let columns = (0..WEATHER_WIDTH)
            .map(|i| {
                let mut column = hist[5 * n..].to_vec();
                column.rotate_right((i + k as usize) % 7);
                column
            })
            .collect();
        cache
            .save_frame(&format!("weather{k}.rl"), &Frame::new(idx.clone(), columns))
            .unwrap();
    }
    let mut cal = history(&cache, d);
    let mut engine = ResidualLoadEngine::new(cache.clone(), None).unwrap();
    let inputs = engine.inputs(None).unwrap().unwrap();
    let k = build_knowledge(&inputs, d);
    let mut stage = StageA::default();
    let month = month_start(d);
    assert_eq!(
        engine.forecast(d, &Series::default(), d).unwrap().1,
        "Stage A model for 2026-03 is being trained"
    );
    stage.train_month(&inputs, month).unwrap();
    cache.save_month(&stage, month).unwrap();
    assert!(cache.load_month(&mut engine.stage, month));
    assert_eq!(engine.stage.models, stage.models);
    let sa = engine
        .stage
        .predict(&k, Some(&inputs), false, None)
        .unwrap();
    let out = engine
        .forecast(d, &Series::default(), d)
        .unwrap()
        .0
        .unwrap();
    let fc = &out.forecast;
    let record = error_record(&inputs, &mut engine.curve, fc)
        .unwrap()
        .unwrap();
    let rec = G::map([
        ("day", G::Str(record.day)),
        (
            "n",
            G::map(record.n.into_iter().map(|(key, v)| {
                (
                    key,
                    G::map([
                        ("hour", G::list(v.hour)),
                        ("occ", G::list(v.occ)),
                        ("e_r", G::list(v.e_r)),
                        ("e_p", G::list(v.e_p)),
                    ]),
                )
            })),
        ),
    ]);
    let scen = residual_scenarios(
        &inputs,
        &k,
        &mut engine.curve,
        fc,
        &cache.load_records().unwrap(),
        true,
    )
    .unwrap();
    let raw = scenario_quantiles(&scen);
    assert_eq!(out.quantiles.as_ref(), Some(&raw));
    let (adjusted, diag) = cal.calibrate(&cache, &raw, &inputs, fc, month);
    let again = Calibration::load(&cache)
        .unwrap()
        .calibrate(&cache, &raw, &inputs, fc, month);
    assert_eq!(again.0, adjusted);
    let model_file = cache
        .folder
        .join(format!("stage_a_{}.rl", month.year_month()));
    let mut bytes = fs::read(&model_file).unwrap();
    bytes[100] ^= 1;
    fs::write(&model_file, bytes).unwrap();
    assert!(!cache.load_month(&mut StageA::default(), month));
    // With a damaged current model, a new process falls back to the last
    // usable month. Re-key the same trees to avoid a second training run.
    let prev = month_start(month.plus_days(-1));
    stage.models = stage
        .models
        .into_iter()
        .map(|((_, lead, target), model)| ((prev, lead, target), model))
        .collect();
    cache.save_month(&stage, prev).unwrap();
    let mut warm = ResidualLoadEngine::new(cache.clone(), None).unwrap();
    let published = k.target_hours(1);
    let known = Series::new(published.clone(), inputs.price.reindex(&published));
    let result = warm.forecast(d, &known, d).unwrap().0.unwrap();
    assert_eq!(result.model_month, prev);
    assert_eq!(result.forecast.point, fc.point);
    assert_eq!(result.quantiles.as_ref(), Some(&adjusted));
    assert_eq!(result.revision["status"], "missing_weekly_fit");
    let repeat = warm.forecast(d, &known, d).unwrap().0.unwrap();
    assert_eq!(repeat.revision, result.revision);
    assert_eq!(
        warm.forecast(d.plus_days(5), &known, d).unwrap().1,
        "Weather forecast for day D+3 is missing from the cache"
    );
    fs::remove_dir_all(cache.folder).unwrap();
    let level = rolling_level(&inputs.meas.column(0)).unwrap();
    let hours = k.target_hours(3);
    let weather = k
        .weather
        .iter()
        .find(|(lead, _)| *lead == weather_lead(3))
        .unwrap()
        .1
        .reindex(&hours);
    let features = stage_a_matrix(
        &weather,
        &calendar_features(&hours),
        &vec![current_level(&k.meas.column(0)); hours.len()],
    )
    .unwrap();
    G::list([
        G::list(stage.audit.iter().map(|a| a.rows as i64)),
        G::Array(Array::from_f64(&[n], &level.values)),
        G::list(sa.index),
        rows(&[
            sa.load_mw,
            sa.wind_on_mw,
            sa.wind_off_mw,
            sa.pv_mw,
            sa.n.into_iter().map(|n| n as f64).collect(),
            sa.k.into_iter().map(|n| n as f64).collect(),
            sa.resid_mw,
        ]),
        G::Float(sa.load_error_mw),
        G::list(fc.point.index.iter().copied()),
        G::list(fc.point.values.iter().copied()),
        G::Float(fc.offset),
        G::Int(fc.anchor_hours as i64),
        G::Float(fc.offset_normal.unwrap()),
        G::Int(fc.anchor_hours_normal.unwrap() as i64),
        G::Float(fc.threshold_mw.unwrap()),
        rec,
        G::Array(Array::from_f64(
            &[scen.len(), fc.point.len()],
            &scen.concat(),
        )),
        rows(&raw),
        rows(&adjusted),
        G::from(diag["status"].as_str().unwrap()),
        G::Int(diag["sample_days"].as_i64().unwrap()),
        G::list(
            features
                .as_slice()
                .chunks(WEATHER_WIDTH + 6)
                .map(|row| G::list(row.iter().copied())),
        ),
    ])
}

#[test]
fn trained() -> std::result::Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("residualload/forecast")?.calls {
        let d = Day::parse(call.arg("day")?.as_str()?).unwrap();
        let start = call.arg("start")?.as_i64()?;
        let history = call.arg("history")?.to_ndarray_f64()?;
        report.add(
            call.compare_result(with_context(clock(issue_time(d) / 1000), || {
                forecast(d, start, history.as_slice())
            })),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn refresh_backoff() {
    use eos_requests::Fixture;
    use std::sync::Arc;
    let cache = folder("backoff");
    let fixtures = Arc::new(Fixtures::new(vec![Fixture::reply(
        "GET",
        "https://www.smard.de/app/chart_data/4169/DE-LU/index_hour.json",
        429,
        b"",
    )]));
    let day = Day::parse("2026-03-26").unwrap();
    let mut engine = ResidualLoadEngine::new(cache.clone(), Some(fixtures.clone())).unwrap();
    let now = issue_time(day) / 1000;
    with_context(clock(now), || {
        assert_eq!(
            engine.forecast(day, &Series::default(), day).unwrap().1,
            "Data cache is being populated"
        );
        engine.wait();
        assert_eq!(engine.status, "rate-limited");
        engine.kick(day);
        engine.wait();
        assert_eq!(fixtures.outgoing().len(), 1);
    });
    with_context(clock(now + 1800 * US_PER_SECOND), || {
        engine.kick(day);
        engine.wait();
        assert_eq!(fixtures.outgoing().len(), 2);
    });
    fs::remove_dir_all(cache.folder).unwrap();
}

#[test]
fn incremental_smard_and_damaged_cache() {
    use eos_requests::Fixture;
    let cache = folder("merge");
    let t = Day::parse("2026-11-16").unwrap().epoch_days() * DAY;
    let old = Frame::new(vec![t - HOUR, t], vec![vec![2.0, 3.0]; 5]);
    cache.save_frame("smard.rl", &old).unwrap();
    let stamp = t / 1_000_000;
    let mut replies = vec![];
    for (_, id, region) in data::SERIES {
        let base = format!("https://www.smard.de/app/chart_data/{id}/{region}");
        replies.push(Fixture::reply(
            "GET",
            &format!("{base}/index_hour.json"),
            200,
            json!({"timestamps":[stamp]}).to_string().as_bytes(),
        ));
        let body =
            json!({"series":[[stamp,null],[stamp+3600000,40],[null,7],[stamp+7200000,null]]});
        replies.push(Fixture::reply(
            "GET",
            &format!("{base}/{id}_{region}_hour_{stamp}.json"),
            200,
            body.to_string().as_bytes(),
        ));
    }
    let merged = cache
        .update_smard(&Fixtures::new(replies), &|_| panic!())
        .unwrap();
    assert_eq!(merged.index, vec![t - HOUR, t, t + HOUR]);
    assert_eq!(merged.columns, vec![vec![2.0, 3.0, 40.0]; 5]);
    assert_eq!(cache.load_smard().unwrap(), merged);
    let known = Series::new(vec![t], vec![1.0]);
    assert_eq!(
        data::to_inputs(&merged, &vec![], Some(&known))
            .unwrap()
            .price
            .values,
        vec![0.2, 1.0, 4.0]
    );
    let path = cache.folder.join("smard.rl");
    fs::write(&path, b"foreign").unwrap();
    assert!(cache.load_smard().is_none());
    cache
        .save_frame("smard.rl", &Frame::new(vec![t, t], old.columns))
        .unwrap();
    assert!(cache.load_smard().is_none());
    fs::remove_dir_all(cache.folder).unwrap();
}

#[test]
fn malformed_and_sparse_answers() {
    for body in [
        r#"{"series":[[9223372036854775807,1]]}"#,
        r#"{"series":[["NaN",2]]}"#,
        r#"{"series":[[1,{}]]}"#,
    ] {
        assert!(data::parse_smard(body.as_bytes()).is_err());
    }
    let payload = json!(vec![
        json!({"hourly":{"time":["2026-12-01T00:00","2026-12-01T00:00"]}});
        12
    ]);
    assert!(data::parse_weather(payload.to_string().as_bytes()).is_err());
    assert!(rolling_level(&Series::new(vec![0, 120_001 * HOUR], vec![0.0, 1.0])).is_err());
}

#[test]
fn positive_scarcity_slope() {
    let end = Day::parse("2026-03-02").unwrap();
    let start = local_midnight_utc(end.plus_days(-63));
    let index: Vec<_> = (0..63 * 24).map(|i| start + i * HOUR).collect();
    // Eight weeks at the knee, then a week exactly on the exponential branch.
    let x: Vec<_> = (0..index.len())
        .map(|i| i.saturating_sub(56 * 24) as f64 / 20.0)
        .collect();
    let mw = Series::new(
        index.clone(),
        x.iter().map(|x| 30000.0 + 1000.0 * x).collect(),
    );
    let ct = Series::new(index, x.iter().map(|x| 10.0 * (0.12 * x).exp()).collect());
    let (a, b) = tail_line(&mw, &ct, end, 0.985, 0.95);
    assert!(a.abs() < 1e-12 && (b - 0.12).abs() < 1e-12);
}

#[test]
fn refresh_short_history_and_reuse() {
    use eos_requests::Fixture;
    let cache = folder("short-history");
    let today = Day::parse("2024-06-02").unwrap();
    let stamp = Day::parse("2024-01-02").unwrap().epoch_days() * 86_400_000;
    let mut replies = vec![];
    for (_, id, region) in data::SERIES {
        let base = format!("https://www.smard.de/app/chart_data/{id}/{region}");
        replies.push(Fixture::reply(
            "GET",
            &format!("{base}/index_hour.json"),
            200,
            json!({"timestamps":[stamp]}).to_string().as_bytes(),
        ));
        replies.push(Fixture::reply(
            "GET",
            &format!("{base}/{id}_{region}_hour_{stamp}.json"),
            200,
            json!({"series":[[stamp,30]]}).to_string().as_bytes(),
        ));
    }
    let mut hourly = json!({"time":["2024-06-01T00:00"]});
    for lead in WEATHER_LEADS {
        for var in WEATHER_VARS {
            hourly[format!("{var}_previous_day{lead}")] = json!([1.0]);
        }
    }
    let payload = json!(vec![json!({"hourly":hourly}); WEATHER_POINTS.len()]);
    replies.push(Fixture::reply(
        "GET",
        data::PREVIOUS,
        200,
        payload.to_string().as_bytes(),
    ));
    let fixtures = Fixtures::new(replies);
    let sleeps = RefCell::new(Vec::new());
    let mut engine = ResidualLoadEngine::new(cache.clone(), None).unwrap();
    let now = issue_time(today) / 1000;
    let mut refresh = |hour: i64| {
        with_context(clock(now + hour * 3600 * US_PER_SECOND), || {
            engine
                .run_once(today, &fixtures, &|s| sleeps.borrow_mut().push(s))
                .unwrap();
        });
        fixtures.outgoing().len()
    };
    assert_eq!(refresh(0), 12); // five index/chunk pairs, two weather chunks
    assert_eq!(refresh(3), 12);
    assert_eq!(refresh(4), 22); // only SMARD
    assert_eq!(refresh(7), 23); // only weather
    assert_eq!(*sleeps.borrow(), vec![1.75 * 92.0 * 60.0 / 300.0]);
    assert_eq!(engine.status, "ready");
    assert_eq!(cache.load_weather().unwrap().len(), WEATHER_LEADS.len());
    let mut stage = StageA::default();
    let month = month_start(today);
    assert!(cache.load_month(&mut stage, month));
    assert!(stage.has_month(month));
    assert!(stage.models.values().all(Option::is_none));
    fs::remove_dir_all(cache.folder).unwrap();
}

#[test]
fn calibration_distinguishes_missing_and_damaged_archives() {
    let cache = folder("calibration");
    let policy = json!({"basis_version":BASIS_VERSION,"window_days":60.0,"mode":"normalized"});
    fs::write(
        cache
            .folder
            .join(format!("calibration_policy_{BASIS_VERSION}.json")),
        policy.to_string(),
    )
    .unwrap();
    let mut engine = ResidualLoadEngine::new(cache.clone(), None).unwrap();
    let mut issue = |date: &str| {
        let day = Day::parse(date).unwrap();
        let out = fixed(&mut engine, day, &Series::default(), day)
            .unwrap()
            .0
            .unwrap();
        let raw = (0..5)
            .map(|i| vec![i as f64; out.forecast.point.len()])
            .collect();
        let mut calibration = Calibration::load(&cache).unwrap();
        let (q, diagnostic) = calibration.calibrate(
            &cache,
            &raw,
            &Inputs::default(),
            &out.forecast,
            out.model_month,
        );
        assert_eq!(q, raw);
        diagnostic
    };
    let first = issue("2026-10-21");
    assert_eq!(first["status"], "insufficient_history");
    assert_eq!(first["window_days"], json!(60.0));
    assert_eq!(issue("2026-02-01")["status"], "insufficient_history");
    let doc: Json = serde_json::from_slice(&cache.archive().unwrap()).unwrap();
    assert!(doc["entries"]["2026-10-21"].is_object());
    assert!(doc["entries"]["2026-02-01"].is_object());
    cache
        .save_archive(br#"{"schema_version":1,"basis_version":"old","entries":{}}"#.to_vec())
        .unwrap();
    assert_eq!(issue("2026-02-02")["status"], "unconfigured");
    fs::write(
        cache.folder.join(format!("calibration_{BASIS_VERSION}.rl")),
        b"truncated",
    )
    .unwrap();
    assert_eq!(issue("2026-02-03")["status"], "unconfigured");
    fs::remove_dir_all(cache.folder).unwrap();
}

#[test]
fn fallback_propagates_unexpected_source_failures() {
    use eos_requests::Fixture;
    let Value::Model(smard) =
        model_validate_json(&elec_price_smard_common_settings(), "{}", None).unwrap()
    else {
        panic!()
    };
    let Value::Model(energy) = model_validate_json(
        &elec_price_energy_charts_common_settings(&energy_charts_bidding_zones()),
        "{}",
        None,
    )
    .unwrap() else {
        panic!()
    };
    let start = datetime_in(1_733_785_200_000_000, "Europe/Berlin").unwrap();
    let mut state = State::default();
    let mut prices = PriceInputs {
        cache: None,
        settings: &smard,
        timezone: "Europe/Berlin",
        start: Some(&start),
        hours: Some(48),
        force_update: false,
        fees: None,
        state: &mut state,
        wait: &|_| {},
    };
    let fixtures = Fixtures::new(vec![
        Fixture::reply(
            "GET",
            "https://www.smard.de/app/chart_data/4169/DE/index_quarterhour.json",
            503,
            b"",
        ),
        Fixture::reply(
            "GET",
            "https://api.energy-charts.info/price",
            200,
            &[b'['; 25],
        ),
    ]);
    assert!(
        matches!(request_forecast(&mut prices, &energy, None, &fixtures), Err(e) if e.class == "NotSupported")
    );
    assert_eq!(fixtures.outgoing().len(), 2);
}

#[test]
fn models_refit_and_reset_are_local_and_scoped_to_the_current_month() {
    let cache = folder("models");
    let today = Day::parse("2026-03-26").unwrap();
    let start = local_midnight_utc(month_start(today).plus_days(-80));
    let index: Vec<_> = (0..1600).map(|i| start + i * HOUR).collect();
    let frame = |width| Frame::new(index.clone(), vec![vec![100.; index.len()]; width]);
    cache.save_frame("smard.rl", &frame(5)).unwrap();
    for k in WEATHER_LEADS {
        cache
            .save_frame(&format!("weather{k}.rl"), &frame(WEATHER_WIDTH))
            .unwrap();
    }
    let unrelated = cache.folder.join("stage_a_2025-12.rl");
    fs::write(&unrelated, b"other month").unwrap();
    with_context(clock(issue_time(today) / 1000), || {
        let mut engine = ResidualLoadEngine::new(cache.clone(), None).unwrap();
        assert_eq!(engine.model_status()["can_train"], true);
        assert!(engine.reset_model().is_err());
        let ((), logged) = eos_log::capture(eos_log::Level::Info, || {
            engine.retrain().unwrap();
            assert_eq!(engine.status, "training");
            engine.wait();
        });
        assert_eq!(
            texts(logged),
            [
                "INFO ResidualLoad: training stage A models for 2026-03",
                "INFO ResidualLoad: training for 2026-03 completed in 0 s",
            ]
        );
        let trained = engine.model_status();
        assert_eq!(trained["fitted"], 16, "{trained}");
        assert_eq!(trained["last_fit"], iso_utc(issue_time(today)));
        assert_eq!(trained["can_reset"], true);
        let path = cache
            .folder
            .join(format!("stage_a_{}.rl", trained["month"].as_str().unwrap()));
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"incomplete fit").unwrap();
        assert_eq!(engine.model_status()["can_reset"], false);
        assert!(engine.reset_model().is_err());
        assert_eq!(engine.model_status()["fitted"], 16);
        fs::write(path, bytes).unwrap();
        engine.reset_model().unwrap();
        assert_eq!(engine.model_status()["fitted"], 0);
        assert!(engine.stage.models.is_empty());
        assert!(!cache.load_month(&mut StageA::default(), month_start(today)));
        assert_eq!(cache.load_smard().unwrap(), frame(5));
        assert_eq!(cache.load_weather().unwrap().len(), WEATHER_LEADS.len());
        assert_eq!(fs::read(unrelated).unwrap(), b"other month");
    });
    fs::remove_dir_all(cache.folder).unwrap();
}

fn texts(entries: Vec<eos_log::Entry>) -> Vec<String> {
    let text = |e: eos_log::Entry| format!("{} {}", e.level.name(), e.message);
    entries.into_iter().map(text).collect()
}

/// The reference has other files, so its messages about damaged ones cannot be recorded.
#[test]
fn damaged_files_failed_updates_and_repeated_fallbacks_are_logged() {
    let cache = folder("damaged");
    let path = |name: String| cache.folder.join(name);
    let load = || {
        let (engine, logged) = eos_log::capture(eos_log::Level::Info, || {
            ResidualLoadEngine::new(cache.clone(), None).unwrap()
        });
        (engine, texts(logged))
    };
    assert_eq!(load().1, [""; 0]);
    for name in ["records", "calibration"] {
        fs::write(path(format!("{name}_{BASIS_VERSION}.rl")), "x").unwrap();
    }
    fs::write(
        path(format!("calibration_policy_{BASIS_VERSION}.json")),
        "{}",
    )
    .unwrap();
    let (mut engine, logged) = load();
    let damaged = "ValueError: the checksum differs: the file is damaged or of another version";
    let calibration = |reason: &str| {
        format!("WARNING ResidualLoad: calibration unavailable ({reason}); raw U3 retained")
    };
    let history = |reason: &str| {
        format!("WARNING ResidualLoad: could not read error history ({reason}); rebuilding")
    };
    assert_eq!(logged, [history(damaged), calibration(damaged)]);
    // Each file has its own reason: the content of the policy, a folder, no permission.
    fs::remove_file(path(format!("calibration_{BASIS_VERSION}.rl"))).unwrap();
    fs::remove_file(path(format!("records_{BASIS_VERSION}.rl"))).unwrap();
    fs::create_dir(path(format!("records_{BASIS_VERSION}.rl"))).unwrap();
    assert_eq!(
        load().1,
        [
            history("ValueError: not a regular file"),
            calibration("ValueError: calibration policy differs")
        ]
    );
    let policy = path(format!("calibration_policy_{BASIS_VERSION}.json"));
    fs::set_permissions(&policy, PermissionsExt::from_mode(0o000)).unwrap();
    // The administrator may read every file.
    if fs::read(&policy).is_err() {
        assert_eq!(
            load().1[1],
            calibration("PermissionError: Permission denied (os error 13)")
        );
    }
    let month = Day::parse("2026-03-01").unwrap();
    fs::write(path("stage_a_2026-03.rl".into()), "x").unwrap();
    let (loaded, logged) = eos_log::capture(eos_log::Level::Info, || {
        crate::engine::load_models(&cache, &mut StageA::default(), month)
    });
    assert!(!loaded);
    assert_eq!(
        texts(logged),
        [format!(
            "WARNING ResidualLoad: could not read saved model stage_a_2026-03.rl ({damaged}); \
             retraining"
        )]
    );

    let hour = 3_600_000_000;
    let ((), logged) = eos_log::capture(eos_log::Level::Info, || {
        for at in [0, 6, 7] {
            with_context(clock(1_790_000_000_000_000 + at * hour), || {
                engine.log_fallback("no known prices");
            });
        }
        let fixtures = Fixtures::new(vec![]);
        let day = Day::parse("2026-03-26").unwrap();
        assert!(engine.run_once(day, &fixtures, &|_| {}).is_err());
    });
    let logged = texts(logged);
    let fallback = "WARNING ElecPriceResidualLoad: falling back to ETS (no known prices)";
    assert_eq!(logged[..2], [fallback; 2]);
    let reason = engine.last_error.unwrap();
    assert_eq!(
        logged[2..],
        [format!(
            "WARNING ResidualLoad: background update failed ({reason}); using ETS"
        )]
    );
    fs::remove_dir_all(cache.folder).unwrap();
}
