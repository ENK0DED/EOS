//! Replay written market dates, all revision features, and first publication.
use eos_data::timestamp::{datetime_in, datetime_utc};
use eos_parity::{Array, Case, Error, Report, Value as G};
use eos_pricefeed::{elecpricerevision::*, elecpricerevisionlive::*};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

fn context(now: i64) -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now))
}

fn grids(issue: &str) -> Vec<(i64, i64)> {
    let mut stamp = hours(issue).unwrap()[0];
    let mut grid = Vec::new();
    for h in 1..=5 {
        let date = datetime_in(stamp + 30 * 3_600_000_000, ZONE)
            .unwrap()
            .to_date_string()
            .unwrap();
        let stamps = hours(&date).unwrap();
        stamp = stamps[0];
        grid.extend(stamps.into_iter().map(|t| (t, h)));
    }
    grid
}

fn features(issue: &str, mode: &str) -> G {
    let mut published = Vec::new();
    let mut rows = Vec::new();
    for (stamp, horizon) in grids(issue) {
        if horizon == 1 {
            published.push(Published {
                stamp,
                actual: published.len() as f64,
                curve: 3.0,
            });
        } else {
            rows.push(Row {
                stamp,
                horizon,
                components: std::array::from_fn(|k| ((rows.len() * (k + 1)) % 19) as f64),
                anchor: 1.25,
                up: 3.0,
                down: 4.0,
            });
        }
    }
    let mut prev: Vec<_> = rows
        .iter()
        .map(|r| Row {
            horizon: r.horizon + 1,
            components: [1.0; 6],
            anchor: 2.5,
            ..*r
        })
        .collect();
    match mode {
        "incomplete" => published[0].actual = f64::NAN,
        "horizon" => rows[0].horizon = 5,
        "duplicate" => prev.extend_from_within(..),
        _ => {}
    }
    feature_frame(&rows, &published, Some(&prev), issue)
        .unwrap()
        .map_or(G::Null, |features| {
            G::Array(Array::from_f64(
                &[features.len(), 37],
                features.as_flattened(),
            ))
        })
}

#[test]
fn written_dates_and_features() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pricefeed/hours")?.calls {
        let day = call.arg("day")?.as_str()?;
        report.add(call.compare_result(G::list(with_context(context(0), || hours(day).unwrap()))));
    }
    for call in &Case::load("pricefeed/features")?.calls {
        let issue = call.arg("issue")?.as_str()?;
        let mode = call.arg("mode")?.as_str()?;
        report.add(call.compare_result(with_context(context(0), || features(issue, mode))));
    }
    report.finish();
    Ok(())
}

fn encode(c: Correction) -> G {
    let keys = [
        "status",
        "basis_version",
        "observed_at",
        "had_previous",
        "week",
    ];
    let meta = G::map(keys.iter().filter_map(|&k| {
        c.meta.get(k).map(|v| {
            (
                k,
                match v {
                    Value::Bool(b) => G::Bool(*b),
                    Value::String(s) => G::Str(s.clone()),
                    _ => panic!("metadata"),
                },
            )
        })
    }));
    G::list([
        G::list(c.point),
        c.quantiles
            .map_or(G::Null, |q| G::list(q.into_iter().map(G::list))),
        meta,
    ])
}

fn publish(root: &Path, issue: &str, mode: &str, fit: &str) -> G {
    let folder = root.join(format!("revision_{BASIS_VERSION}"));
    fs::create_dir_all(&folder).unwrap();
    let snap = folder.join(format!("issue-{issue}.json"));
    if !fit.is_empty() {
        fs::write(folder.join("weights-2026-11-23.json"), fit).unwrap();
    }
    if mode == "old" {
        fs::write(&snap, "{}").unwrap();
    }
    let mut known = BTreeMap::new();
    let mut stage = BTreeMap::new();
    let mut forecast = Vec::new();
    for (stamp, horizon) in grids(issue) {
        let mut mw = [20000.0, 30000.0, 5000.0, 3000.0, 2000.0];
        if horizon == 1 {
            known.insert(stamp, if mode == "incomplete" { f64::NAN } else { 12.0 });
        } else {
            if mode == "missing" && forecast.is_empty() {
                mw[4] = f64::NAN;
            }
            let adjustment =
                (mode == "previous").then_some(if forecast.len() % 2 == 0 { 0.24 } else { 1.37 });
            forecast.push(ForecastHour {
                stamp,
                point: 10.0,
                residual: 20000.0,
                adjustment,
            });
        }
        stage.insert(stamp, StageHour { horizon, mw });
    }
    if mode == "short" {
        forecast.pop();
    }
    if mode == "previous" {
        let mut doc = json!({"issue":"2026-11-23","basis_version":BASIS_VERSION,
            "hours":forecast.iter().map(|r|datetime_utc(r.stamp).unwrap().isoformat('T').unwrap()).collect::<Vec<_>>(),
            "raw":{"horizon":forecast.iter().map(|r|stage[&r.stamp].horizon+1).collect::<Vec<_>>()}});
        for key in COMPONENTS
            .into_iter()
            .chain(["curve_up10", "curve_down10", "anchor"])
        {
            doc["raw"][key] = json!(vec![1.0; forecast.len()]);
        }
        fs::write(folder.join("issue-2026-11-23.json"), doc.to_string()).unwrap();
    }
    let bands = vec![vec![7.0; forecast.len()]; 2];
    let run = |fc: &[ForecastHour]| {
        encode(
            correct(&RevisionInputs {
                folder: root,
                issue,
                forecast: fc,
                known: &known,
                offset: 1.25,
                quantiles: if mode == "no bands" {
                    None
                } else {
                    Some(&bands)
                },
                stage: &|| {
                    Ok(stage
                        .iter()
                        .map(|(&t, s)| {
                            (
                                t,
                                StageHour {
                                    horizon: s.horizon,
                                    mw: s.mw,
                                },
                            )
                        })
                        .collect())
                },
                curve: &|points| Ok(points.iter().map(|(_, r)| r / 2000.0).collect()),
            })
            .unwrap(),
        )
    };
    let first = run(&forecast);
    if !snap.exists() || mode == "old" {
        return G::list([first]);
    }
    let saved = fs::read(&snap).unwrap();
    let doc: Value = serde_json::from_slice(&saved).unwrap();
    for item in &mut forecast {
        item.point = 8.0;
    }
    let second = run(&forecast);
    let floats = |v: &Value| G::list(v.as_array().unwrap().iter().map(|x| x.as_f64().unwrap()));
    G::list([
        first,
        second,
        G::Bool(saved == fs::read(&snap).unwrap()),
        floats(&doc["anchor_adjustment_ct"]),
        floats(&doc["raw"]["anchor"]),
        floats(&doc["d1"]["actual"]),
        G::list(
            doc["hours"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap()),
        ),
    ])
}

#[test]
fn daily_issues() -> Result<(), Error> {
    let mut report = Report::new();
    for (i, call) in Case::load("pricefeed/correct")?.calls.iter().enumerate() {
        let issue = call.arg("issue")?.as_str()?;
        let mode = call.arg("mode")?.as_str()?;
        let fit = call.arg("fit")?.as_str()?;
        let now = hours(issue).unwrap()[0] + (if mode == "early" { 779 } else { 780 }) * 60_000_000;
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("daily-{}-{i}", std::process::id()));
        fs::create_dir(&root).unwrap();
        report.add(call.compare_result(with_context(context(now), || {
            publish(&root, issue, mode, fit)
        })));
        fs::remove_dir_all(&root).unwrap();
    }
    report.finish();
    Ok(())
}
