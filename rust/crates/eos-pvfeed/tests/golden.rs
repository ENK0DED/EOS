//! Replay of parity/targets/pvfeed.py.
#[path = "../../eos-loadfeed/tests/common/mod.rs"]
mod common;
use common::*;
use eos_data::sequence::DataSequence;
use eos_loadfeed::support::{datetime, number};
use eos_parity::Value as G;
use eos_providersettings::{prediction::*, seams::PredictionProviderIds};
use eos_pvfeed::*;
use eos_pydantic::schema::ModelClass;
use eos_time::datetimeutil::Input;
use std::cell::Cell;
use std::sync::Arc;

fn class() -> Arc<ModelClass> {
    let ids: Arc<dyn PredictionProviderIds> = Arc::new(Ids(&[
        akkudoktor::ID,
        homeassistant::ID,
        pvnode::ID,
        forecastsolar::ID,
        solcast::ID,
        vrm::ID,
    ]));
    let provider_ids = &ids;
    let pv_local = pvforecastakkudoktorlocal::pv_forecast_akkudoktor_local_common_settings();
    let pv_adaptive = pvakkuadapt::pv_forecast_adaptive_akkudoktor_common_settings(&pv_local);
    let pv_forecastsolar = pvforecastforecastsolar::pv_forecast_forecast_solar_common_settings();
    let pv_homeassistant = pvforecasthomeassistant::pv_forecast_home_assistant_common_settings();
    let pv_import = pvforecastimport::pv_forecast_import_common_settings();
    let pv_pvlib = pvforecastpvlib::pv_forecast_pv_lib_common_settings();
    let pv_pvnode = pvforecastpvnode::pv_forecast_pv_node_common_settings();
    let pv_solcast = pvforecastsolcast::pv_forecast_solcast_common_settings();
    let pv_vrm = pvforecastvrm::pv_forecast_vrm_common_settings();
    let pv_plane = pvforecast::pv_forecast_plane_setting();
    pvforecast::pv_forecast_common_settings(
        provider_ids,
        &pvforecast::Nested {
            akkudoktor: &pv_local,
            adaptive: &pv_adaptive,
            pvforecastimport: &pv_import,
            vrm: &pv_vrm,
            homeassistant: &pv_homeassistant,
            pvlib: &pv_pvlib,
            pvnode: &pv_pvnode,
            forecastsolar: &pv_forecastsolar,
            solcast: &pv_solcast,
            plane: &pv_plane,
        },
    )
}
/// The reference quotes the damaged entries, this port names position and kind.
const HOMEASSISTANT: [(&str, Option<&str>); 14] = [
    (
        "Skipping malformed forecast entry 'a': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 0 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'b': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 1 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'c': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 2 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'a': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 0 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T06:15:00+02:00'}: 'watts'",
        Some("Skipping malformed forecast entry at index 1 (dict of size 1): KeyError: 'watts'"),
    ),
    (
        "Skipping malformed forecast entry {'watts': 3.0}: 'datetime'",
        Some("Skipping malformed forecast entry at index 2 (dict of size 1): KeyError: 'datetime'"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': 'garbage', 'watts': 4.0}: Date string garbage does not match any known formats.",
        Some("Skipping malformed forecast entry at index 3 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T06:45:00+02:00', 'watts': 'x'}: could not convert string to float: 'x'",
        Some("Skipping malformed forecast entry at index 5 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T07:00:00+02:00', 'watts': None}: float() argument must be a string or a real number, not 'NoneType'",
        Some(
            "Skipping malformed forecast entry at index 6 (dict of size 2): TypeError: float() argument must be a string or a real number, not 'NoneType'",
        ),
    ),
    (
        "Skipping malformed forecast entry {'datetime': 1787033700.5, 'watts': [1]}: float() argument must be a string or a real number, not 'list'",
        Some("Skipping malformed forecast entry: 9 in this answer, the first 5 are named above."),
    ),
    (
        "Skipping malformed forecast entry {'datetime': [1], 'watts': 6.0}: Unsupported date input type: <class 'list'>",
        None,
    ),
    (
        "Skipping malformed forecast entry 'not an entry': string indices must be integers, not 'str'",
        None,
    ),
    (
        "Skipping malformed forecast entry 3: 'int' object is not subscriptable",
        None,
    ),
    (
        "Skipping malformed forecast entry {'datetime': 'x', 'watts': 1.0}: Date string x does not match any known formats.",
        Some("Skipping malformed forecast entry at index 0 (dict of size 2): ValueError"),
    ),
];

/// As [`HOMEASSISTANT`].
const FORECASTSOLAR: [(&str, Option<&str>); 13] = [
    (
        "Forecast.Solar: skipping unparseable timestamp 'not a date': Unable to parse string [not a date]",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 11 (str of size 10): ParserError",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-13-01 12:00:00': Unable to parse string [2025-13-01 12:00:00]",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 13 (str of size 19): ParserError",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 07:41:12': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 0 (str of size 19): InvalidTimezone",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 08:00:00': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 1 (str of size 19): InvalidTimezone",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 09:00:00': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 2 (str of size 19): InvalidTimezone",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 10:00:00': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 3 (str of size 19): InvalidTimezone",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 11:00:00': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp at index 4 (str of size 19): InvalidTimezone",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 12:00:00': Mars/Base",
        Some(
            "Forecast.Solar: skipping unparseable timestamp: 11 in this answer, the first 5 are named above.",
        ),
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 13:00:00': Mars/Base",
        None,
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 14:00:00': Mars/Base",
        None,
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 15:00:00': Mars/Base",
        None,
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 16:00:00': Mars/Base",
        None,
    ),
    (
        "Forecast.Solar: skipping unparseable timestamp '2025-01-01 16:52:40': Mars/Base",
        None,
    ),
];

/// As [`HOMEASSISTANT`].
const PVNODE: [(&str, Option<&str>); 2] = [
    (
        "pvnode: skipping unparseable timestamp 'garbage': Unable to parse string [garbage]",
        Some("pvnode: skipping unparseable timestamp at index 8 (str of size 7): ParserError"),
    ),
    (
        "pvnode: skipping unparseable timestamp 12345: Unable to parse string [12345]",
        Some("pvnode: skipping unparseable timestamp at index 9 (int): ParserError"),
    ),
];

/// As [`HOMEASSISTANT`].
const SOLCAST: [(&str, Option<&str>); 1] = [(
    "Solcast: skipping unparseable period_end 'garbage': Date string garbage does not match any known formats.",
    Some("Solcast: skipping unparseable period_end at index 4 (str of size 7): ValueError"),
)];

fn updates(name: &str, own: &[(&str, Option<&str>)]) {
    let class = class();
    replay_own(name, own, |c| {
        let id = c.arg("provider").unwrap().as_str().unwrap();
        let model = settings(&class, &value(c.arg("settings").unwrap()));
        assert!(enabled(&model, id));
        let setup = c.arg("setup").unwrap();
        let t = fixtures(c);
        let zone = setup.get("timezone").unwrap().as_str().ok();
        let mut seq = DataSequence::new(record_class(id == akkudoktor::ID), id);
        seq.settings.timezone = zone.map(str::to_string);
        for before in c.arg("before").unwrap().as_list().unwrap() {
            let pair = before.as_list().unwrap();
            seq.update_value(
                &date(&pair[0]),
                pair[1]
                    .as_map()
                    .unwrap()
                    .iter()
                    .map(|(k, v)| (k.clone(), value(v)))
                    .collect(),
            )
            .unwrap();
        }
        let site = PlaneInputs {
            settings: &model,
            zone,
            latitude: number(&value(setup.get("latitude").unwrap())),
            longitude: number(&value(setup.get("longitude").unwrap())),
        };
        let hours = setup.get("hours").unwrap().as_i64().unwrap();
        let start = match setup.get("ems_start").unwrap() {
            G::Null => None,
            p => Some(date(p)),
        };
        let err = logged(eos_log::Level::Info, || match id {
            akkudoktor::ID => {
                let draws = c.arg("draws").unwrap().as_list().unwrap();
                let n = Cell::new(0);
                let next = || {
                    let j = n.get();
                    n.set(j + 1);
                    draws[j].as_f64().unwrap()
                };
                akkudoktor::update(
                    &mut seq,
                    &akkudoktor::AkkudoktorInputs {
                        site,
                        start: start.as_ref().unwrap(),
                        hours,
                        latitude_offset: &next,
                    },
                    &t,
                )
                .err()
            }
            homeassistant::ID => homeassistant::update(
                &mut seq,
                &homeassistant::HomeAssistantInputs {
                    settings: &model,
                    zone,
                    hours,
                    start: start.as_ref(),
                    supervisor_token: c
                        .arg("environ")
                        .unwrap()
                        .get("SUPERVISOR_TOKEN")
                        .ok()
                        .map(|x| x.as_str().unwrap()),
                    entity_state: None,
                },
                &t,
            )
            .err(),
            forecastsolar::ID => forecastsolar::update(&mut seq, &site, &t).err(),
            pvnode::ID => pvnode::update(&mut seq, &site, &t).err(),
            vrm::ID => vrm::update(
                &mut seq,
                &vrm::VrmInputs {
                    settings: &model,
                    zone,
                    hours,
                    start: start.as_ref().unwrap(),
                },
                &t,
            )
            .err(),
            solcast::ID => solcast::update(
                &mut seq,
                &solcast::SolcastInputs {
                    settings: &model,
                    zone,
                },
                &t,
            )
            .err(),
            _ => panic!("unknown provider {id}"),
        });
        result(&mut seq, &t, err, None)
    })
}
#[test]
fn akkudoktor_updates() {
    updates("pvfeed/akkudoktor/update_data", &[])
}
#[test]
fn solar_updates() {
    updates("pvfeed/forecastsolar/update_data", &FORECASTSOLAR)
}
#[test]
fn solcast_updates() {
    updates("pvfeed/solcast/update_data", &SOLCAST)
}
#[test]
fn homeassistant_updates() {
    updates("pvfeed/homeassistant/update_data", &HOMEASSISTANT)
}
#[test]
fn pvnode_updates() {
    updates("pvfeed/pvnode/update_data", &PVNODE)
}
#[test]
fn vrm_updates() {
    updates("pvfeed/vrm/update_data", &[])
}
#[test]
fn period_minutes() {
    replay("pvfeed/solcast/period_minutes", |c| {
        G::Int(solcast::period_minutes(c.arg("period").unwrap().as_str().unwrap_or("")).unwrap())
    })
}
#[test]
fn intervals() {
    replay("pvfeed/forecastsolar/interval_power", |c| {
        let slots = forecastsolar::interval_power(
            &value(c.arg("watts").unwrap()),
            &value(c.arg("timezone").unwrap()),
            c.arg("setup")
                .unwrap()
                .get("timezone")
                .unwrap()
                .as_str()
                .ok(),
        )
        .unwrap();
        G::map([
            (
                "slots",
                integers(&slots.keys().copied().collect::<Vec<_>>()),
            ),
            (
                "power",
                floats(&slots.values().copied().collect::<Vec<_>>()),
            ),
        ])
    })
}
#[test]
fn report() {
    replay("pvfeed/akkudoktor/report_ac_power_and_measurement", |c| {
        let mut seq = DataSequence::new(record_class(true), akkudoktor::ID);
        for row in c.arg("rows").unwrap().as_list().unwrap() {
            let values = row.as_list().unwrap();
            let dt = datetime(
                Input::Str(values[0].as_str().unwrap().into()),
                Some("Europe/Berlin"),
            )
            .unwrap();
            seq.update_value(
                &dt,
                [DC, AC, akkudoktor::MEASURED]
                    .into_iter()
                    .zip(&values[1..])
                    .map(|(k, v)| (k.into(), value(v)))
                    .collect(),
            )
            .unwrap();
        }
        G::Str(akkudoktor::report_ac_power_and_measurement(&mut seq).unwrap())
    })
}

#[test]
fn adapter_state_needs_no_transport_or_token() {
    let model = settings(
        &class(),
        &value(&G::map([
            ("provider", G::from(homeassistant::ID)),
            (
                "homeassistant",
                G::map([("entity_id", G::from("sensor.pv1_power_now"))]),
            ),
        ])),
    );
    let stamp = "2024-10-27T01:00:00Z";
    let entity = value(&G::map([(
        "attributes",
        G::map([(
            "forecast",
            G::list([G::map([
                ("datetime", G::from(stamp)),
                ("watts", G::Float(30.125)),
            ])]),
        )]),
    )]));
    let t = eos_requests::Fixtures::new(vec![]);
    let start = datetime(Input::Str(stamp.into()), Some("Europe/Berlin")).unwrap();
    let mut seq = DataSequence::new(record_class(false), homeassistant::ID);
    let inputs = homeassistant::HomeAssistantInputs {
        settings: &model,
        zone: Some("Europe/Berlin"),
        hours: 24,
        start: Some(&start),
        supervisor_token: None,
        entity_state: Some(&entity),
    };
    homeassistant::update(&mut seq, &inputs, &t).unwrap();
    assert!(t.outgoing().is_empty());
    let class = seq.record_class().clone();
    let rows = seq.records().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(number(&class.get(&rows[0], AC).unwrap()), Some(30.12));
    assert_eq!(number(&class.get(&rows[0], DC).unwrap()), None);

    // A text or an object has no entry, however long it is.
    let settings = eos_loadfeed::support::section(&model, "homeassistant").unwrap();
    let keys = (0..10_000).map(|i| (i.to_string(), G::Int(i)));
    for (forecast, count) in [
        (G::Str("x".repeat(10_000)), 10_000),
        (G::map(keys), 10_000),
        (G::from("[]"), 2),
    ] {
        let state = value(&G::map([("attributes", G::map([("forecast", forecast)]))]));
        let (error, entries) = eos_log::capture(eos_log::Level::Info, || {
            homeassistant::parse(&state, settings, None).unwrap_err()
        });
        assert_eq!(
            error.message,
            "Entity 'sensor.pv1_power_now' attribute 'forecast' contained no usable forecast \
             entries."
        );
        // The first entries, their number and the error.
        assert_eq!(entries.len(), if count > 5 { 7 } else { 3 }, "{entries:?}");
    }
}

#[test]
fn inline_plane_uses_north_as_zero_and_kw() {
    let model = settings(
        &class(),
        &value(&G::map([
            ("provider", G::from(pvnode::ID)),
            ("pvnode", G::map([("api_key", G::from("dummy-token"))])),
            (
                "planes",
                G::list([G::map([
                    ("surface_tilt", G::Float(27.5)),
                    ("surface_azimuth", G::Float(185.)),
                    ("peakpower", G::Float(4.5)),
                ])]),
            ),
        ])),
    );
    let site = PlaneInputs {
        settings: &model,
        latitude: Some(52.52),
        longitude: Some(13.405),
        zone: None,
    };
    let body = pvnode::inline_body(&site).unwrap();
    use eos_loadfeed::support::{field, list};
    let strings = list(field(&body, "strings"));
    assert_eq!(strings.len(), 1);
    assert_eq!(number(field(&strings[0], "slope")), Some(27.5));
    assert_eq!(number(field(&strings[0], "orientation")), Some(185.));
    assert_eq!(number(field(&strings[0], "power_kw")), Some(4.5));
}

#[test]
fn extreme_periods_and_gaps_are_bounded() {
    assert!(solcast::period_minutes("PT9999999999999999999999H").is_err());
    assert!(forecastsolar::integrate(i64::MIN, i64::MAX, &Default::default()).is_err());
    let watts = value(&G::map([
        ("1970-01-01T01:00:00Z", G::Float(20.)),
        ("2099-12-31T12:00:00Z", G::Float(40.)),
    ]));
    let slots = forecastsolar::interval_power(&watts, &"UTC".into(), None).unwrap();
    assert_eq!(slots.len(), 192);
    assert!(slots.values().all(|w| w.is_nan()));
}
