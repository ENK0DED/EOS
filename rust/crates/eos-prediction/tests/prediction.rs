//! Offline registry through the same configuration, measurement and sequences as the EMS.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{
    cache_in_file::{Control, Function, Signature},
    coreabc::Registry,
    filestore::set_tempdir,
};
use eos_config::config::ConfigEos;
use eos_coremodel::pyjson;
use eos_data::{
    DataError, Result,
    measurement::Measurement,
    sequence::SeriesQuery,
    store::{MemoryStore, RecordStore},
    timestamp::{DbTimestamp, datetime_in, datetime_utc, instant_us, parse_datetime},
};
use eos_parity::{Case, Report, Value as Golden};
use eos_prediction::{
    Inputs, Prediction, Window, cache_request, historic_hours_min, prediction_provider_ids,
    request_config_context,
};

use eos_pricefeed::elecpriceabc::{KEYS, KWH};
use eos_providersettings::seams::ProviderKind;
use eos_pydantic::value::{Dict, Value};
use eos_requests::Fixtures;
use eos_tarifffeed::common::duration_seconds;
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;
use std::cell::Cell;
use support::World;

const HOUR: i64 = 3_600_000_000;
const START: i64 = 1_767_225_600_000_000;

fn config(w: &World) -> ConfigEos {
    w.config(
        vec![
            ("EOS_DIR".into(), w.text.clone()),
            ("EOS_CONFIG_DIR".into(), w.text.clone()),
        ],
        Dict::new(),
        &Dict::new(),
    )
    .unwrap()
}
fn merge(c: &mut ConfigEos, text: &str) {
    let Value::Dict(settings) = pyjson::loads(text).unwrap() else {
        panic!("settings object")
    };
    c.merge_settings_from_dict(&settings).unwrap();
}
fn measurement(c: &ConfigEos) -> Measurement {
    Measurement::new(c.section("measurement").unwrap(), &[]).unwrap()
}
fn refresh(p: &mut Prediction, c: &ConfigEos) -> Result<()> {
    let t = Fixtures::new(Vec::new());
    let result = p.update_data(
        &mut Inputs::new(
            c,
            &mut measurement(c),
            Some(&datetime_utc(START)?),
            &Registry::new(),
            &t,
        ),
        false,
        false,
    );
    assert!(t.outgoing().is_empty());
    result
}
fn values(p: &mut Prediction, c: &ConfigEos, key: &str) -> Vec<f64> {
    p.key_to_raw_series(c, key, None, None, true)
        .unwrap()
        .values
        .as_floats()
}

#[test]
fn providers_match_rest_and_settings_and_dynamic_presence() -> Result<()> {
    let w = World::new("registry");
    let mut c = config(&w);
    let mut p = Prediction::new(&c)?;
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../parity/rest/golden/a/prediction.json"
    ))
    .unwrap();
    let exchange = &fixture["exchanges"][0];
    assert_eq!(exchange["request"]["target"], "/v1/prediction/providers");
    let mut ids = p.provider_ids();
    assert_eq!(&ids[..4], eos_weather::weather::weather_provider_ids());
    assert_eq!(ids.last(), Some(&"PresenceHistory"));
    ids.sort_unstable();
    assert_eq!(
        serde_json::to_string(&ids).unwrap(),
        exchange["response"]["body"]["text"]
    );
    for kind in [
        ProviderKind::Weather,
        ProviderKind::ElecFee,
        ProviderKind::ElecPrice,
        ProviderKind::FeedInTariff,
        ProviderKind::Load,
        ProviderKind::PVForecast,
    ] {
        assert_eq!(
            prediction_provider_ids(kind),
            c.sections()
                .providers
                .prediction_provider_ids
                .prediction_provider_ids(kind)
        );
    }
    assert!(p.enabled_provider_ids(&c).is_empty());
    assert!(p.record_keys(&c).is_empty());
    assert!(p.provider_by_id("Unknown").is_err());
    assert!(
        p.key_to_array(&c, "weather_temp_air", &SeriesQuery::default())
            .unwrap_err()
            .is_key_error()
    );
    assert!(
        p.provider_by_id("PVForecastAdaptiveAkkudoktor")?
            .sequence
            .record_class()
            .has_key("pvforecast_adaptive_raw_ac_power")
    );
    assert!(
        p.provider_by_id("LoadAkkudoktorAdjusted")?
            .sequence
            .record_class()
            .has_key(eos_loadfeed::loadakkudoktor::MEAN)
    );
    merge(
        &mut c,
        r#"{"measurement":{"channels":{"occupied":{"quantity":"presence","unit":"1"}}},"presence":{"zones":{"hall":{"measurement_key":"occupied"}},"provider":"PresenceHistory"}}"#,
    );
    p.configure(&c)?;
    assert!(
        p.record_keys(&c)
            .contains(&"presence_probability_hall".to_owned())
    );
    Ok(())
}

#[test]
fn all_imports_and_queries() -> Result<()> {
    let w = World::new("imports");
    let mut c = config(&w);
    let mut p = Prediction::new(&c)?;
    merge(
        &mut c,
        r#"{
        "weather":{"provider":"WeatherImport","weatherimport":{"import_json":"{\"weather_temp_air\":[-1,2]}"}},
        "elecfee":{"provider":"ElecFeeImport","elecfeeimport":{"import_json":"{\"elecfee_consumption_amt_wh\":[0.00005,0.00006]}"}},
        "elecprice":{"provider":"ElecPriceImport","elecpriceimport":{"import_json":"{\"elecprice_marketprice_wh\":[0.00025,0.0005]}"}},
        "feedintariff":{"provider":"FeedInTariffImport","feedintariffimport":{"import_json":"{\"feed_in_tariff_wh\":[0.0001,0.0002]}"}},
        "load":{"provider":"LoadImport","loadimport":{"import_json":"{\"loadforecast_power_w\":[300,400]}"}},
        "pvforecast":{"provider":"PVForecastImport","pvforecastimport":{"import_json":"{\"pvforecast_ac_power\":[125,0]}"}}
    }"#,
    );
    refresh(&mut p, &c)?;
    assert_eq!(
        p.enabled_provider_ids(&c),
        [
            "WeatherImport",
            "ElecFeeImport",
            "ElecPriceImport",
            "FeedInTariffImport",
            "LoadImport",
            "PVForecastImport"
        ]
    );
    for (key, expected) in [
        ("weather_temp_air", [-1., 2.]),
        ("elecfee_consumption_amt_wh", [0.00005, 0.00006]),
        (KWH, [0.25, 0.5]),
        ("feed_in_tariff_wh", [0.0001, 0.0002]),
        (eos_loadfeed::POWER, [300., 400.]),
        (eos_pvfeed::AC, [125., 0.]),
    ] {
        let series = p.key_to_raw_series(&c, key, None, None, true)?;
        assert_eq!(series.index, [START, START + HOUR], "{key}");
        assert_eq!(series.values.as_floats(), expected, "{key}");
    }
    assert!(!p.record_keys_writable(&c).contains(&KWH.to_owned()));
    let q = SeriesQuery {
        start: Some(datetime_utc(START)?),
        end: Some(datetime_utc(START + 2 * HOUR)?),
        ..Default::default()
    };
    let keys = vec![eos_loadfeed::POWER.to_owned(), eos_pvfeed::AC.to_owned()];
    let frame = p.keys_to_dataframe(&c, &keys, &q)?;
    assert_eq!(frame.columns[0].values.as_floats(), [300., 400.]);
    assert_eq!(p.key_to_array(&c, &keys[1], &q)?.as_floats(), [125., 0.]);
    assert!(p.provider_by_id("LoadImport")?.update_datetime.is_none());
    p.key_delete_by_datetime(&c, eos_pvfeed::AC, None, Some(&datetime_utc(START + HOUR)?))?;
    assert_eq!(values(&mut p, &c, eos_pvfeed::AC), [0.]);
    Ok(())
}

#[test]
fn file_then_inline_and_error_paths() -> Result<()> {
    let w = World::new("files");
    let mut c = config(&w);
    let file = w.root.join("load.json");
    std::fs::write(&file, r#"{"loadforecast_power_w":[1,2,3]}"#).unwrap();
    merge(&mut c,&w.rooted_in(r#"{"load":{"provider":"LoadImport","loadimport":{"import_file_path":"<root>/load.json","import_json":"{\"loadforecast_power_w\":[4,null]}"}}}"#));
    let mut p = Prediction::new(&c)?;
    refresh(&mut p, &c)?;
    assert_eq!(values(&mut p, &c, eos_loadfeed::POWER), [4., 2., 3.]);
    let tariff = w.root.join("tariff.json");
    // Only a plain dict is filtered by the prefix of the section, the number makes it one.
    let text = r#"{"feed_in_tariff_wh":[0.0001,0.0002],"version":1}"#;
    std::fs::write(&tariff, text).unwrap();
    merge(&mut c,&w.rooted_in(r#"{"feedintariff":{"provider":"FeedInTariffImport","feedintariffimport":{"import_file_path":"<root>/tariff.json"}}}"#));
    refresh(&mut p, &c)?;
    assert_eq!(values(&mut p, &c, "feed_in_tariff_wh"), [0.0001, 0.0002]);
    merge(&mut c,&w.rooted_in(r#"{"pvforecast":{"provider":"PVForecastImport","pvforecastimport":{"import_json":""}}}"#));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_file(tariff).unwrap();
    let e = refresh(&mut p, &c).unwrap_err();
    assert_eq!(e.class, "RuntimeError");
    for file in ["load.json", "tariff.json"] {
        let missing = format!("No such file or directory: '{}/{file}'", w.text);
        assert!(e.message.contains(&missing), "{}", e.message);
    }
    let empty = "Invalid JSON string (str of size 0): Expecting value: line 1 column 1 (char 0)";
    assert!(e.message.contains(empty), "{}", e.message);
    // The log and the error of the update never quote the file, e.g. one that is being written.
    for (text, told) in [
        (
            r#"{"interval":"15 min","loadforecast_power_w":[378.25,5192.75,"#,
            "(str of size 60): Expecting value: line 1 column 61 (char 60)",
        ),
        (
            r#"{"loadforecast_power_w":[1,"Mustermann"]}"#,
            "Error processing values for key 'loadforecast_power_w': ValidationError",
        ),
        (
            r#"{"start_datetime":"Mustermann","loadforecast_power_w":[1]}"#,
            "Invalid start_datetime in import data",
        ),
        (
            r#"{"Mustermann":[1]}"#,
            "Allowed keys: date_time, loadforecast_power_w",
        ),
        (
            r#"{"data":{},"dtypes":{"Mustermann":"bool"}}"#,
            "): KeyError",
        ),
        (r#"["Mustermann"]"#, "Invalid JSON string (str of size 14)"),
    ] {
        std::fs::write(w.root.join("load.json"), text).unwrap();
        let mut failed = None;
        let logged =
            eos_log::capture(eos_log::Level::Debug, || failed = refresh(&mut p, &c).err()).1;
        let logged = format!("{logged:?}{}", failed.unwrap().message);
        assert!(logged.contains(told), "{told}: {logged}");
        assert!(
            !logged.contains("5192.75") && !logged.contains("Mustermann"),
            "{logged}"
        );
    }
    Ok(())
}

#[test]
fn fixed_quarters_charge_before_tax_and_deduct_after_percentage() -> Result<()> {
    let w = World::new("fixed");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{
        "prediction":{"hours":1},
        "elecfee":{"provider":"ElecFeeFixed","elecfeefixed":{
            "consumption_amt_kwh":{"windows":[{"start_time":"00:00","duration":"24 hours","value":0.04}]},
            "consumption_percent_amt":{"windows":[{"start_time":"00:00","duration":"24 hours","value":19}]},
            "feedin_amt_kwh":{"windows":[{"start_time":"00:00","duration":"24 hours","value":0.01}]},
            "feedin_percent_amt":{"windows":[{"start_time":"00:00","duration":"24 hours","value":10}]}
        }},
        "feedintariff":{"provider":"FeedInTariffFixed","feedintarifffixed":{"feed_in_tariff_amt_kwh":{"windows":[{"start_time":"00:00","duration":"24 hours","value":0.15}]}}},
        "elecprice":{"provider":"ElecPriceFixed","elecpricefixed":{"elecprice_marketprice_amt_kwh":{"windows":[
            {"start_time":"00:00","duration":"30 minutes","value":0.1},
            {"start_time":"00:30","duration":"30 minutes","value":0.25}
        ]}}}
    }"#,
    );
    let mut p = Prediction::new(&c)?;
    refresh(&mut p, &c)?;
    let prices = [0.1, 0.1, 0.25, 0.25].map(|v| v / 1000.);
    assert_eq!(values(&mut p, &c, KEYS.raw), prices);
    assert_eq!(
        values(&mut p, &c, KEYS.gross),
        prices.map(|v| (v + 0.04 / 1000.) * 119. / 100.)
    );
    assert_eq!(
        values(&mut p, &c, "feed_in_tariff_wh"),
        [0.15 / 1000. * 90. / 100. - 0.01 / 1000.; 4]
    );
    assert_eq!(
        instant_us(p.highest_orig_datetime("ElecPriceFixed").unwrap())?,
        START + HOUR * 3 / 4
    );
    let q = SeriesQuery {
        start: Some(datetime_utc(START)?),
        end: Some(datetime_utc(START + HOUR)?),
        interval: Some(duration_seconds(900)?),
        ..Default::default()
    };
    assert_eq!(
        p.key_to_series(&c, KEYS.raw, &q)?.values.as_floats(),
        prices
    );
    Ok(())
}

#[test]
fn fixed_empty_defaults_and_bounded_schedule() -> Result<()> {
    let w = World::new("zero");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"elecprice":{"provider":"ElecPriceFixed"},"elecfee":{"provider":"ElecFeeFixed"},"feedintariff":{"provider":"FeedInTariffFixed"}}"#,
    );
    let mut p = Prediction::new(&c)?;
    refresh(&mut p, &c)?;
    // An empty schedule charges nothing in each quarter of the horizon.
    for hours in [48, 8192] {
        merge(&mut c, &format!(r#"{{"prediction":{{"hours":{hours}}}}}"#));
        refresh(&mut p, &c)?;
        for key in [KEYS.raw, KEYS.gross, "feed_in_tariff_wh"] {
            assert_eq!(values(&mut p, &c, key), vec![0.; hours * 4], "{key}");
        }
        assert_eq!(p.provider_by_id("ElecFeeFixed")?.sequence.len(), hours * 4);
    }
    merge(
        &mut c,
        r#"{"prediction":{"hours":8193},"elecprice":{"elecpricefixed":{"elecprice_marketprice_amt_kwh":{"windows":[{"start_time":"00:00","duration":"30 minutes","value":0.1}]}}}}"#,
    );
    assert!(
        refresh(&mut p, &c)
            .unwrap_err()
            .message
            .contains("fixed schedule")
    );
    c.set_nested_value("prediction/hours", &Value::None)
        .unwrap();
    let start = datetime_utc(START)?;
    let error = p
        .update_provider(
            "ElecPriceFixed",
            &mut Inputs::new(
                &c,
                &mut measurement(&c),
                Some(&start),
                &Registry::new(),
                &Fixtures::new(Vec::new()),
            ),
            false,
            false,
        )
        .unwrap_err();
    assert_eq!(error.class, "TypeError");
    assert_eq!(error.message, "bad operand type for abs(): 'NoneType'");
    Ok(())
}

#[test]
fn presence_limits_do_not_disable_fixed_prices() -> Result<()> {
    let w = World::new("presence-limit");
    let mut c = config(&w);
    let id = "k".repeat(1025);
    let settings = r#"{"measurement":{"channels":{"occupied":{"quantity":"presence","unit":"1"}}},"presence":{"zones":{"LONG_ZONE":{"measurement_key":"occupied"}}},"elecprice":{"provider":"ElecPriceFixed"}}"#;
    merge(&mut c, &settings.replace("LONG_ZONE", &id));
    let mut p = Prediction::new(&c)?;
    let t = Fixtures::new(Vec::new());
    let mut m = measurement(&c);
    let cache = Registry::new();
    let start = datetime_utc(START)?;
    let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
    p.update_provider("ElecPriceFixed", &mut inputs, false, false)?;
    assert_eq!(values(&mut p, &c, KEYS.gross), [0.; 192]);
    assert!(
        p.update_provider("Missing", &mut inputs, false, false)
            .is_err()
    );
    inputs.start = None;
    assert!(
        p.update_provider("ElecPriceFixed", &mut inputs, false, false)
            .unwrap_err()
            .message
            .contains("add")
    );
    Ok(())
}

#[test]
fn a_measured_value_without_a_forecast_is_no_pv_forecast_slot() -> Result<()> {
    let w = World::new("pvslots");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"pvforecast":{"provider":"PVForecastAkkudoktor"}}"#,
    );
    let mut p = Prediction::new(&c)?;
    let sequence = &mut p.provider_by_id("PVForecastAkkudoktor")?.sequence;
    let (ac, measured) = (
        "pvforecast_ac_power",
        "pvforecastakkudoktor_ac_power_measured",
    );
    for (minutes, values) in [
        (0, vec![(ac, 100.0), (measured, 90.0)]),
        (15, vec![(measured, 95.0)]),
        (30, vec![("pvforecast_dc_power", 50.0)]),
        (60, vec![(ac, 200.0)]),
    ] {
        let values = values.into_iter().map(|(k, v)| (k.into(), v.into()));
        sequence.update_value(
            &datetime_utc(START + minutes * HOUR / 60)?,
            values.collect(),
        )?;
    }
    let mut minutes = |key, dropna| {
        let series = p.key_to_raw_series(&c, key, None, None, dropna).unwrap();
        let stamps = series.index.iter().map(|t| (t - START) * 60 / HOUR);
        stamps.collect::<Vec<_>>()
    };
    assert_eq!(minutes(ac, false), [0, 30, 60]);
    assert_eq!(minutes(ac, true), [0, 60]);
    assert_eq!(minutes(measured, false), [0, 15, 30, 60]);
    Ok(())
}

#[test]
fn a_measured_value_before_the_forecast_does_not_shift_the_resampled_slots() -> Result<()> {
    let w = World::new("pvgrid");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"pvforecast":{"provider":"PVForecastAkkudoktor"}}"#,
    );
    let ac = "pvforecast_ac_power";
    let mut p = Prediction::new(&c)?;
    let sequence = &mut p.provider_by_id("PVForecastAkkudoktor")?.sequence;
    for (minutes, key, value) in [
        (15, "pvforecastakkudoktor_ac_power_measured", 3.0),
        (60, ac, 4.0),
        (120, ac, 8.0),
    ] {
        let time = datetime_utc(START + minutes * HOUR / 60)?;
        sequence.update_value(&time, vec![(key.into(), Value::Float(value))])?;
    }
    // The expected values are those of upstream at d7ec2cbe.
    let mut query = SeriesQuery {
        dropna: false,
        fill_method: Some("none".into()),
        ..Default::default()
    };
    for boundary in ["context", "strict"] {
        query.boundary = boundary.into();
        let series = p.key_to_series(&c, ac, &query)?;
        assert_eq!(series.index, [START + HOUR, START + 2 * HOUR]);
        assert_eq!(series.values.as_floats(), [4.0, 8.0]);
        assert_eq!(p.key_to_array(&c, ac, &query)?.as_floats(), [4.0, 8.0]);
    }
    let mut frame = |query: &SeriesQuery| {
        let frame = p.keys_to_dataframe(&c, &[ac.into()], query).unwrap();
        let index = frame.index.unwrap();
        let minutes = index.iter().map(|t| instant_us(t).unwrap() - START);
        let values = frame.columns[0].values.as_floats();
        minutes
            .map(|us| us * 60 / HOUR)
            .zip(values)
            .collect::<Vec<_>>()
    };
    // Without bounds, a frame starts at the first record of any kind.
    assert_eq!(frame(&query), [(15, 4.0), (75, 8.0)]);
    query.start = Some(datetime_utc(START + HOUR)?);
    query.end = Some(datetime_utc(START + 3 * HOUR)?);
    assert_eq!(frame(&query), [(60, 4.0), (120, 8.0)]);
    Ok(())
}

#[test]
fn dst_and_provider_lookback() -> Result<()> {
    let w = World::new("dst");
    let mut c = config(&w);
    merge(&mut c, r#"{"prediction":{"hours":24,"historic_hours":1}}"#);
    for (date, elapsed) in [
        ("2026-03-28T23:00:00Z", 23),
        ("2026-03-29T10:00:00Z", 24),
        ("2026-10-24T22:00:00Z", 25),
    ] {
        let start = datetime_in(instant_us(&parse_datetime(date)?)?, "Europe/Berlin")?;
        let window = Window::new(
            &c,
            Some(&start),
            historic_hours_min("ElecPriceResidualLoad"),
        )?;
        assert_eq!(window.total_hours, Some(elapsed));
        assert_eq!(
            instant_us(window.keep_datetime.as_ref().unwrap())?,
            instant_us(&start)? - 840 * HOUR
        );
        assert_eq!(window.keep_hours, Some(840));
    }
    let missing = Window::new(&c, None, 0)?;
    assert!(missing.keep_datetime.is_none() && missing.end_datetime.is_none());
    merge(
        &mut c,
        r#"{"prediction":{"hours":0,"historic_hours":null}}"#,
    );
    let zero = Window::new(&c, Some(&datetime_utc(START)?), 0)?;
    assert!(zero.end_datetime.is_none());
    assert_eq!(zero.keep_hours, Some(0));
    Ok(())
}

#[test]
fn price_archive_is_independent_of_fits_and_only_unbounded_on_disk() -> Result<()> {
    let w = World::new("price-history");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"prediction":{"keep_price_history":true,"price_lookback_days":90},"database":{"keep_duration_h":2}}"#,
    );
    for days in [0_i64, 366] {
        assert!(
            c.set_nested_value("prediction/price_lookback_days", &Value::from(days))
                .is_err()
        );
    }
    let id = "ElecPriceEnergyCharts";
    let start = datetime_utc(START)?;
    let registry = Registry::new();
    let transport = Fixtures::new(Vec::new());
    let mut m = measurement(&c);
    for disk in [false, true] {
        let mut p = if disk {
            Prediction::with_stores(&c, |_| Ok(Some(Box::new(MemoryStore::new()))))?
        } else {
            Prediction::new(&c)?
        };
        p.set_updater(id, |u| {
            assert_eq!(u.window.keep_hours, Some(90 * 24));
            Ok(())
        })?;
        let seq = &mut p.provider_by_id(id)?.sequence;
        for days in [400, 56, 1] {
            seq.update_value(
                &datetime_utc(START - days * 24 * HOUR)?,
                vec![("elecprice_marketprice_wh".into(), 0.0002.into())],
            )?;
        }
        p.save()?;
        p.update_provider(
            id,
            &mut Inputs::new(&c, &mut m, Some(&start), &registry, &transport),
            true,
            false,
        )?;
        let seq = &mut p.provider_by_id(id)?.sequence;
        assert_eq!(
            seq.settings.keep_duration_h,
            if disk { None } else { Some(2) }
        );
        assert!(seq.compact_tiers.is_empty());
        assert_eq!(
            instant_us(&seq.min_datetime()?.unwrap())?,
            START - (if disk { 400 } else { 56 }) * 24 * HOUR
        );
        assert_eq!(
            p.provider_by_id("LoadImport")?
                .sequence
                .settings
                .keep_duration_h,
            Some(2)
        );
    }
    Ok(())
}

#[test]
fn persistence_roundtrip_and_vacuum_include_disabled_providers() -> Result<()> {
    let w = World::new("store");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"database":{"keep_duration_h":1},"load":{"provider":"LoadImport","loadimport":{"import_json":"{\"loadforecast_power_w\":[1,2,3]}"}}}"#,
    );
    let mut p = Prediction::with_stores(&c, |_| Ok(Some(Box::new(MemoryStore::new()))))?;
    refresh(&mut p, &c)?;
    p.save()?;
    let seq = &mut p.provider_by_id("LoadImport")?.sequence;
    assert_eq!(seq.db_count_records()?, 3);
    seq.update_value(
        &datetime_utc(START)?,
        vec![(eos_loadfeed::POWER.into(), 100.0.into())],
    )?;
    p.load()?;
    assert_eq!(values(&mut p, &c, eos_loadfeed::POWER), [100., 2., 3.]);
    merge(&mut c, r#"{"load":{"provider":null}}"#);
    p.configure(&c)?;
    p.db_vacuum()?;
    assert_eq!(
        p.provider_by_id("LoadImport")?
            .sequence
            .db_count_records()?,
        2
    );
    assert!(matches!(p.db_get_stats()?,Value::Dict(d) if d.len()==34));
    Ok(())
}

#[test]
fn retry_after_unwind_preserves_order_and_pending_rows() -> Result<()> {
    let w = World::new("retry");
    let c = config(&w);
    let mut prediction = Prediction::new(&c)?;
    let order: Vec<_> = prediction
        .provider_ids()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let mut first = true;
    prediction.set_updater("BrightSky", move |update| {
        let start = update.inputs.start.unwrap();
        if std::mem::take(&mut first) {
            update
                .base
                .sequence
                .update_value(start, vec![("weather_temp_air".into(), 11.0.into())])?;
            panic!("after writing a row");
        }
        assert_eq!(update.base.sequence.len(), 1);
        update
            .base
            .sequence
            .update_value(start, vec![("weather_temp_air".into(), 12.0.into())])?;
        Ok(())
    })?;
    let transport = Fixtures::new(Vec::new());
    let update = |p: &mut Prediction| {
        p.update_provider(
            "BrightSky",
            &mut Inputs::new(
                &c,
                &mut measurement(&c),
                Some(&datetime_utc(START)?),
                &Registry::new(),
                &transport,
            ),
            true,
            true,
        )
    };
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&mut prediction))).is_err()
    );
    assert_eq!(prediction.provider_ids(), order);
    update(&mut prediction)?;
    assert_eq!(prediction.provider_by_id("BrightSky")?.sequence.len(), 1);
    assert_eq!(prediction.provider_ids(), order);
    Ok(())
}

#[test]
fn pass_exposes_partial_writes_and_borrowed_measurement_after_error() -> Result<()> {
    let w = World::new("order");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"weather":{"provider":"BrightSky"},"pvforecast":{"provider":"PVForecastPVLib"},"prediction":{"historic_hours":1}}"#,
    );
    let mut p = Prediction::new(&c)?;
    let start = datetime_utc(START)?;
    let m = &mut measurement(&c);
    let cache = Registry::new();
    let transport = Fixtures::new(Vec::new());
    let mut inputs = Inputs::new(&c, m, Some(&start), &cache, &transport);
    for hour in [-2, -1] {
        p.provider_by_id("BrightSky")?.sequence.update_value(
            &datetime_utc(START + hour * HOUR)?,
            vec![("weather_temp_air".into(), 10.0.into())],
        )?;
    }
    p.set_updater("BrightSky", |u| {
        assert!(u.force_update);
        assert_eq!(u.base.sequence.records()?.len(), 1);
        let date = u.inputs.start.unwrap();
        u.base
            .sequence
            .update_value(date, vec![("weather_temp_air".into(), 11.0.into())])?;
        u.base.update_datetime = Some(date.clone());
        Err(DataError::value("weather failed"))
    })?;
    p.set_updater("PVForecastPVLib", |u| {
        assert!(u.force_update);
        let weather =
            u.others
                .key_to_raw_series(u.inputs.config, "weather_temp_air", None, None, true)?;
        assert_eq!(weather.index, [START - HOUR, START]);
        assert_eq!(weather.values.as_floats(), [10., 11.]);
        assert_eq!(
            instant_us(
                u.others
                    .provider_by_id("BrightSky")?
                    .update_datetime
                    .as_ref()
                    .unwrap()
            )?,
            START
        );
        u.inputs
            .measurement
            .sequence
            .update_value(u.inputs.start.unwrap(), vec![])?;
        Err(DataError::value("PV failed"))
    })?;
    let error = p.update_data(&mut inputs, false, true).unwrap_err();
    assert_eq!(error.class, "RuntimeError");
    assert_eq!(
        error.message,
        "Provider BrightSky fails on update - enabled=True, force_enable=False, force_update=True:\nweather failed\nProvider PVForecastPVLib fails on update - enabled=True, force_enable=False, force_update=True:\nPV failed"
    );
    assert_eq!(inputs.measurement.sequence.len(), 1);
    assert_eq!(p.provider_ids().len(), 34);
    assert_eq!(p.provider_ids()[0], "BrightSky");
    Ok(())
}

#[test]
fn forcing_disabled_provider_does_not_change_selection() -> Result<()> {
    let w = World::new("force");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"load":{"loadimport":{"import_json":"{\"loadforecast_power_w\":[55]}"}}}"#,
    );
    let mut p = Prediction::new(&c)?;
    let start = datetime_utc(START)?;
    let cache = Registry::new();
    let mut m = measurement(&c);
    let t = Fixtures::new(Vec::new());
    let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &t);
    p.update_provider("LoadImport", &mut inputs, false, true)?;
    assert!(p.provider_by_id("LoadImport")?.sequence.is_empty());
    p.update_provider("LoadImport", &mut inputs, true, false)?;
    assert_eq!(p.provider_by_id("LoadImport")?.sequence.len(), 1);
    assert!(p.enabled_provider_ids(&c).is_empty());
    assert!(
        p.key_to_raw_series(&c, eos_loadfeed::POWER, None, None, true)
            .unwrap_err()
            .is_key_error()
    );
    p.set_updater("LoadImport", |_| Err(DataError::value("forced failure")))?;
    assert_eq!(
        p.update_provider("LoadImport", &mut inputs, true, true)
            .unwrap_err()
            .message,
        "forced failure"
    );
    assert!(p.check_registration().is_err());
    // All forced failures belong to disabled providers and are ignored by bulk update.
    p.update_data(&mut inputs, true, true)?;
    Ok(())
}

#[test]
fn cache_holds_a_second_change_until_forced_or_expired() -> Result<()> {
    let w = World::new("cache");
    let mut c = config(&w);
    let registry = Registry::new();
    set_tempdir(&registry, Some(w.root.clone()));
    let calls = Cell::new(0);
    let invoke = |config: &ConfigEos, hour: i64, force: bool| -> Result<String> {
        with_context(
            Context::new(
                TzSource::Bundled,
                Environ::tz("UTC"),
                Clock::Frozen(START + hour * HOUR),
            ),
            || {
                let wrapper = cache_request(
                    config,
                    &["prediction/hours"],
                    Function {
                        name: "request".into(),
                        qualname: "Forecast.request".into(),
                        signature: Signature::default(),
                        code_hash: "forecast-v1".into(),
                    },
                    None,
                )?;
                let result = wrapper
                    .call(
                        &registry,
                        &[],
                        &[],
                        &Control {
                            force_update: Some(force),
                            ..Default::default()
                        },
                        |_, _| {
                            calls.set(calls.get() + 1);
                            Ok(Value::from(format!("fetch {}", calls.get())))
                        },
                    )
                    .map_err(DataError::from_core)?;
                Ok(result.as_str_like().unwrap().to_owned())
            },
        )
    };
    assert!(request_config_context(&c, &[]).is_err());
    assert_eq!(
        request_config_context(&c, &["prediction/hours", "prediction/historic_hours"])?,
        request_config_context(&c, &["prediction/historic_hours", "prediction/hours"])?
    );
    assert_eq!(invoke(&c, 0, false)?, "fetch 1");
    merge(&mut c, r#"{"prediction":{"historic_hours":36}}"#);
    assert_eq!(invoke(&c, 0, false)?, "fetch 1");
    merge(&mut c, r#"{"prediction":{"hours":24}}"#);
    assert_eq!(invoke(&c, 0, false)?, "fetch 2");
    merge(&mut c, r#"{"prediction":{"hours":12}}"#);
    assert_eq!(invoke(&c, 0, false)?, "fetch 2");
    assert_eq!(invoke(&c, 0, true)?, "fetch 3");
    assert_eq!(invoke(&c, 0, false)?, "fetch 3");
    assert_eq!(invoke(&c, 2, false)?, "fetch 4");
    assert_eq!(calls.get(), 4);
    Ok(())
}

#[test]
fn existing_store_loads_only_its_own_namespace() -> Result<()> {
    let w = World::new("load-store");
    let mut c = config(&w);
    merge(&mut c, r#"{"load":{"provider":"LoadImport"}}"#);
    let mut saved = MemoryStore::new();
    let row = pyjson::loads(r#"{"date_time":"2026-01-01T00:00:00Z","loadforecast_power_w":251}"#)
        .unwrap();
    saved.save_records("LoadImport", vec![(DbTimestamp::from_instant(START), row)])?;
    let mut p = Prediction::with_stores(&c, |_| Ok(Some(Box::new(saved.clone()))))?;
    p.load()?;
    assert_eq!(values(&mut p, &c, eos_loadfeed::POWER), [251.]);
    assert!(p.provider_by_id("LoadVrm")?.sequence.records()?.is_empty());
    Ok(())
}

#[test]
fn import_refresh_keeps_the_rest_timestamp_and_respects_data_interval() -> Result<()> {
    let w = World::new("dated");
    let mut c = config(&w);
    merge(
        &mut c,
        r#"{"load":{"provider":"LoadImport","loadimport":{"import_json":"{\"start_datetime\":\"2026-01-01T01:00:00Z\",\"interval\":\"15 minutes\",\"loadforecast_power_w\":[55,98]}"}}}"#,
    );
    let mut p = Prediction::new(&c)?;
    p.provider_by_id("LoadImport")?.update_datetime = Some(datetime_utc(START - HOUR)?);
    refresh(&mut p, &c)?;
    let series = p.key_to_raw_series(&c, eos_loadfeed::POWER, None, None, true)?;
    assert_eq!(series.index, [START + HOUR, START + 5 * HOUR / 4]);
    assert_eq!(series.values.as_floats(), [55., 98.]);
    assert_eq!(
        instant_us(
            p.provider_by_id("LoadImport")?
                .update_datetime
                .as_ref()
                .unwrap()
        )?,
        START - HOUR
    );
    Ok(())
}

/// What a run logged, as the reference logged it.
fn messages(entries: Vec<eos_log::Entry>) -> Golden {
    Golden::list(entries.into_iter().map(|e| {
        Golden::list([
            Golden::from(e.level.name()),
            Golden::from(e.module),
            Golden::Str(e.message),
        ])
    }))
}

/// The records of the fixed providers after each update.
fn fixed_updates(steps: &[(i64, String)]) -> Vec<Golden> {
    let w = World::new("schedule");
    let mut c = config(&w);
    let mut p = Prediction::new(&c).unwrap();
    let mut m = measurement(&c);
    let cache = Registry::new();
    let transport = Fixtures::new(Vec::new());
    let mut updates = Vec::new();
    for (start, settings) in steps {
        merge(&mut c, settings);
        let start = datetime_in(start * 1_000_000, "Europe/Berlin").unwrap();
        let mut inputs = Inputs::new(&c, &mut m, Some(&start), &cache, &transport);
        p.update_data(&mut inputs, false, false).unwrap();
        let mut results = Vec::new();
        for id in ["ElecFeeFixed", "ElecPriceFixed", "FeedInTariffFixed"] {
            let seq = &mut p.provider_by_id(id).unwrap().sequence;
            let keys = seq.record_keys();
            let class = seq.record_class().clone();
            let mut rows = Vec::new();
            for record in seq.records().unwrap() {
                let mut row = vec![Golden::Int(
                    record.date_time().unwrap().int_timestamp().unwrap(),
                )];
                for key in keys.iter().filter(|s| *s != "date_time") {
                    row.push(match class.get(record, key).unwrap() {
                        Value::Float(value) => Golden::Float(value),
                        Value::None => Golden::Null,
                        value => panic!("Unexpected {key}: {value:?}"),
                    });
                }
                rows.push(Golden::list(row));
            }
            results.push(Golden::list(rows));
        }
        updates.push(Golden::list(results));
    }
    updates
}

#[test]
fn fixed_forecasts_match_python_across_clock_changes_and_gaps() {
    let mut report = Report::new();
    for call in Case::load("prediction/fixed_forecasts").unwrap().calls {
        let start = call.arg("start").unwrap().as_i64().unwrap();
        let settings = call.arg("settings").unwrap().as_str().unwrap();
        let (mut updates, logged) = eos_log::capture(eos_log::Level::Info, || {
            fixed_updates(&[(start, settings.to_owned())])
        });
        report.add(call.compare_result(Golden::list([updates.remove(0), messages(logged)])));
    }
    report.finish();
}

#[test]
fn fixed_schedule_changes_replace_stored_prices_and_report_gaps() {
    let mut report = Report::new();
    for call in Case::load("prediction/fixed_schedule_changes")
        .unwrap()
        .calls
    {
        let steps: Vec<(i64, serde_json::Value)> =
            serde_json::from_str(call.arg("steps").unwrap().as_str().unwrap()).unwrap();
        let steps: Vec<_> = steps.iter().map(|(at, s)| (*at, s.to_string())).collect();
        let (results, logged) = eos_log::capture(eos_log::Level::Info, || fixed_updates(&steps));
        report.add(call.compare_result(Golden::map([
            ("results", Golden::list(results)),
            ("messages", messages(logged)),
        ])));
    }
    report.finish();
}
