//! Golden load forecasts, meter calls and consumption probabilities.
mod common;
use common::*;
use eos_data::sequence::DataSequence;
use eos_loadfeed::{
    interpolator::Interpolator, loadakkudoktor::*, loadvrm, record_class, support::datetime,
};
use eos_log::Level;
use eos_parity::{Array, Value as G};
use eos_providersettings::{prediction::*, seams::PredictionProviderIds};
use eos_pydantic::{
    schema::ModelClass,
    value::{Dict, Value},
};
use eos_requests::Fixtures;
use eos_time::datetimeutil::Input;
use std::sync::Arc;

fn class() -> Arc<ModelClass> {
    let ids: Arc<dyn PredictionProviderIds> = Arc::new(Ids(&[ID, ADJUSTED_ID, loadvrm::ID]));
    load::load_common_settings(
        &ids,
        &load::Nested {
            loadakkudoktor: &loadakkudoktor::load_akkudoktor_common_settings(),
            loadimport: &loadimport::load_import_common_settings(),
            vrm: &loadvrm_settings(),
        },
    )
}
use eos_providersettings::prediction::loadvrm::load_vrm_common_settings as loadvrm_settings;
#[test]
fn profiles() {
    replay("loadfeed/akkudoktor/load_data", |c| {
        let p = load_data(Some(c.arg("energy").unwrap().as_f64().unwrap())).unwrap();
        G::Array(Array::from_f64(
            &[366, 2, 24],
            p.as_flattened().as_flattened(),
        ))
    })
}
#[test]
fn updates() {
    let class = class();
    replay("loadfeed/akkudoktor/update_data", |c| {
        let setup = c.arg("setup").unwrap();
        let start = date(setup.get("ems_start").unwrap());
        let zone = setup.get("timezone").unwrap().as_str().ok();
        let meter = c.arg("meter").unwrap();
        let id = if matches!(meter, G::Null) {
            ID
        } else {
            ADJUSTED_ID
        };
        let model = settings(
            &class,
            &Value::Dict(Dict::from_str_pairs(vec![
                ("provider".into(), id.into()),
                (
                    "loadakkudoktor".into(),
                    Value::Dict(Dict::from_str_pairs(vec![(
                        "loadakkudoktor_year_energy_kwh".into(),
                        value(c.arg("energy").unwrap()),
                    )])),
                ),
            ])),
        );
        let keys = if meter.as_map().is_ok_and(|d| d.iter().len() > 0) {
            vec!["meter".into()]
        } else {
            vec![]
        };
        let bound = |k| {
            meter
                .get(k)
                .ok()
                .map(|v| datetime(Input::Str(v.as_str().unwrap().into()), zone).unwrap())
        };
        let first = bound("first");
        let last = bound("last");
        let readings = meter.get("values").ok().map(|v| v.to_f64s().unwrap());
        let meter = first.as_ref().zip(last.as_ref()).map(|(first, last)| {
            let count = measurement_window(&start, first, last)
                .unwrap()
                .map_or(0, |(s, e)| {
                    ((e.timestamp().unwrap() - s.timestamp().unwrap()) / 3600.) as usize
                });
            Meter {
                first,
                last,
                readings: readings.as_ref().map(|v| &v[..count]).ok_or("meter error"),
            }
        });
        let i = LoadInputs {
            settings: &model,
            start: &start,
            hours: setup.get("hours").unwrap().as_i64().unwrap(),
            zone,
            keys: &keys,
            meter,
        };
        let mut seq = DataSequence::new(record_class(true), id);
        let t = Fixtures::new(vec![]);
        assert!(eos_loadfeed::enabled(&model, id));
        let (outcome, messages) = logged(Level::Info, || {
            let outcome = if id == ADJUSTED_ID {
                update_adjusted(&mut seq, &i, &t)
            } else {
                update(&mut seq, &i, &t)
            };
            if let (Ok((_, status)), Some(last)) = (&outcome, &last)
                && status.stale
            {
                report_stale(&mut None, "meter", last).unwrap();
            }
            outcome
        });
        let mut events = vec![];
        if let Ok((_, s)) = &outcome {
            if s.queried {
                events.push(G::list([
                    G::list(keys.into_iter().map(G::Str)),
                    G::from(id),
                ]))
            }
            if let Some((a, b)) = &s.window {
                events.push(G::list([
                    G::Str(a.str().unwrap()),
                    G::Str(b.str().unwrap()),
                    G::Int(3600),
                ]));
                let mut row = vec![G::from(id)];
                if let Some(message) = &s.failure {
                    row.push(G::Str(message.clone()))
                }
                events.push(G::List(row))
            }
        }
        result(&mut seq, &t, (outcome.err(), messages), Some(events))
    })
}
#[test]
fn stale_meters_warn_once_per_end() {
    replay("loadfeed/akkudoktor/stale_adjustment", |c| {
        let start = date(c.arg("setup").unwrap().get("ems_start").unwrap());
        let mut reported = None;
        G::list(c.arg("ends").unwrap().as_list().unwrap().iter().map(|end| {
            let last = datetime(
                Input::Str(end.as_str().unwrap().into()),
                Some("Europe/Berlin"),
            )
            .unwrap();
            // The first reading is old enough for a full week in every step.
            let first = &last
                .subtract(&eos_time::datetime::Units {
                    days: eos_time::timedelta::Num::Int(10),
                    ..Default::default()
                })
                .unwrap();
            logged(Level::Debug, || {
                if measurement_window(&start, first, &last).unwrap().is_none() {
                    report_stale(&mut reported, "meter", &last).unwrap();
                }
            })
            .1
        }))
    })
}
/// The reference keeps the exact end: a later one in the same second is a new one.
#[test]
fn stale_meters_warn_again_for_an_end_in_the_same_second() {
    let mut reported = None;
    let levels = [".1", ".1", ".9"].map(|fraction| {
        let text = format!("2025-01-01T00:00:00{fraction}Z");
        let last = datetime(Input::Str(text.into()), None).unwrap();
        let ((), entries) = eos_log::capture(Level::Debug, || {
            report_stale(&mut reported, "meter", &last).unwrap();
        });
        entries[0].level
    });
    assert_eq!(levels, [Level::Warning, Level::Debug, Level::Warning]);
}
#[test]
fn consumption() {
    replay("loadfeed/interpolator/consumption", |c| {
        let mut grid =
            Interpolator::new(c.arg("backend").unwrap().as_str().unwrap().parse().unwrap())
                .unwrap();
        let loads = c.arg("loads").unwrap().to_f64s().unwrap();
        let pv = c.arg("pv").unwrap().to_f64s().unwrap();
        let mut legacy = vec![];
        let mut direct = vec![];
        for (x, y) in loads.into_iter().zip(pv) {
            legacy.push(grid.calculate_self_consumption(x, y).unwrap());
            direct.push(grid.calculate_expected_direct_consumption(x, y).unwrap());
        }
        G::map([("legacy", floats(&legacy)), ("direct", floats(&direct))])
    })
}
#[test]
fn vrm() {
    let class = class();
    replay("loadfeed/vrm/update_data_vrm", |c| {
        let model = settings(&class, &value(c.arg("settings").unwrap()));
        let t = fixtures(c);
        let setup = c.arg("setup").unwrap();
        let start = date(setup.get("ems_start").unwrap());
        let i = loadvrm::VrmInputs {
            settings: &model,
            start: &start,
            hours: setup.get("hours").unwrap().as_i64().unwrap(),
            zone: setup.get("timezone").unwrap().as_str().ok(),
        };
        let mut seq = DataSequence::new(record_class(false), loadvrm::ID);
        let error = logged(Level::Info, || loadvrm::update(&mut seq, &i, &t).err());
        result(&mut seq, &t, error, None)
    })
}
