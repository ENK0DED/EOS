//! Replay provider requests, stored records, and bounded optimizer reads.
use eos_data::{
    record::RecordClass,
    sequence::DataSequence,
    series::Series,
    timestamp::{datetime_in, datetime_utc, instant_us},
    validity::validity_seconds,
};
use eos_numeric::py;
use eos_parity::{Case, Error, Report, Value as G};
use eos_pricefeed::{
    elecpriceabc::*, elecpriceakkudoktor as ak, elecpriceenergycharts as ec, elecpricesmard as sm,
    elecpricetibber as tb, priceabc,
};
use eos_providersettings::prediction::{
    elecpriceakkudoktor::*, elecpriceenergycharts::*, elecpricesmard::*, elecpricetibber::*,
};
use eos_pydantic::{
    model::model_validate_json,
    schema::{Field, Type},
    value::Value,
};
use eos_requests::{Fixtures, Transport};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::Value as Json;
use std::cell::RefCell;

// optimization/forecast.py:bounded_forecast_array on the complete record set.
fn optimizer(series: &Series, start: i64, step: i64) -> G {
    let records: Vec<f64> = series.index.iter().map(|t| *t as f64 / 1e6).collect();
    let (stamps, values): (Vec<f64>, Vec<f64>) = records
        .iter()
        .zip(series.values.as_floats())
        .filter(|(_, v)| v.is_finite())
        .unzip();
    let validity = validity_seconds(&stamps, &records);
    let (start, step_seconds) = (start as f64 / 1e6, step as f64);
    G::list((0..21600 / step).map(|n| {
        let left = start + n as f64 * step_seconds;
        let right = left + step_seconds;
        let mut covered = 0.0;
        let mut weighted = 0.0;
        for (i, &stamp) in stamps.iter().enumerate() {
            let next = stamps.get(i + 1).copied().unwrap_or(f64::INFINITY);
            let end = py::min(stamp + validity[i], next);
            let overlap = py::max(0.0, py::min(right, end) - py::max(left, stamp));
            if overlap > 0.0 {
                covered += overlap;
                weighted += overlap / step_seconds * values[i];
            }
        }
        if (covered - step_seconds).abs() < 1e-6 {
            weighted
        } else {
            f64::NAN
        }
    }))
}

type Update =
    fn(&mut DataSequence, &mut PriceInputs<'_>, &dyn Transport) -> eos_pricefeed::Result<()>;

/// Messages as the recorder keeps them: level, module and text.
fn messages(entries: Vec<eos_log::Entry>) -> G {
    G::list(entries.into_iter().map(|e| {
        G::list([
            G::Str(e.level.name().into()),
            G::from(e.module),
            G::Str(e.message),
        ])
    }))
}

fn run(name: &str, config: &Json, transport: &Fixtures) -> G {
    let (result, logged) =
        eos_log::capture(eos_log::Level::Info, || update(name, config, transport));
    let G::List(mut result) = result else {
        panic!("result")
    };
    result.push(messages(logged));
    G::List(result)
}

fn update(name: &str, config: &Json, transport: &Fixtures) -> G {
    let (schema, id, update): (_, _, Update) = match name {
        "akkudoktor" => (
            elec_price_akkudoktor_common_settings(),
            ak::PROVIDER_ID,
            ak::update,
        ),
        "energycharts" => (
            elec_price_energy_charts_common_settings(&energy_charts_bidding_zones()),
            ec::PROVIDER_ID,
            ec::update,
        ),
        "smard" => (
            elec_price_smard_common_settings(),
            sm::PROVIDER_ID,
            sm::update,
        ),
        "tibber" => (
            elec_price_tibber_common_settings(),
            tb::PROVIDER_ID,
            tb::update,
        ),
        _ => panic!("unknown fixture"),
    };
    let mut settings =
        serde_json::json!({"access_token":config["access_token"],"home_id":config["home_id"]});
    if let Some(zone) = config.get("bidding_zone") {
        settings["bidding_zone"] = zone.clone();
    }
    let Value::Model(settings) = model_validate_json(&schema, &settings.to_string(), None).unwrap()
    else {
        panic!("settings")
    };
    let mut seq = DataSequence::new(record_class(), id);
    let zone = config["timezone"].as_str().unwrap();
    let now = config["now"].as_i64().unwrap() * 1_000_000;
    let start = (!config["ems_start"].is_null()).then(|| datetime_in(now, zone).unwrap());
    let mut state = State::default();
    if let Some(highest) = config["highest"].as_i64() {
        state.highest_orig_datetime = Some(datetime_in(highest * 1_000_000, zone).unwrap());
        for pos in 0..config["history"].as_i64().unwrap() {
            seq.update_value(
                &datetime_utc((highest - pos * 3600) * 1_000_000).unwrap(),
                vec![(KEYS.raw.into(), Value::Float(0.0001 + pos as f64 / 1e8))],
            )
            .unwrap();
        }
    }
    let mut fees = config["fees"].as_array().map(|rows| {
        let class = RecordClass::new("ElecFeeDataRecord", None, &[], |b| {
            KEYS.fees.iter().fold(b, |b, key| {
                b.field(
                    key,
                    Type::optional(Type::Float),
                    Field::default(Value::None),
                )
            })
        });
        let mut seq = DataSequence::new(class, "ParityFee");
        for row in rows {
            seq.update_value(
                &datetime_utc(row[0].as_i64().unwrap()).unwrap(),
                KEYS.fees
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (k.to_string(), Value::Float(row[i + 1].as_f64().unwrap())))
                    .collect(),
            )
            .unwrap();
        }
        seq
    });
    let waits = RefCell::new(Vec::new());
    let mut inputs = PriceInputs {
        cache: None,
        settings: &settings,
        timezone: zone,
        start: start.as_ref(),
        hours: config["hours"].as_i64(),
        force_update: config["force"].as_bool().unwrap_or(false),
        fees: fees.as_mut(),
        state: &mut state,
        wait: &|n| waits.borrow_mut().push(n as i64),
    };
    let error = |result| match result {
        Ok(()) => G::Null,
        Err(e) => {
            let e: eos_data::DataError = e;
            G::list([G::Str(e.class.clone()), G::Str(e.py_str())])
        }
    };
    let mut result = error(update(&mut seq, &mut inputs, transport));
    let mut sent = transport.outgoing();
    for then in config["then"].as_array().into_iter().flatten() {
        let transport = Fixtures::from_json(&then[1].to_string()).unwrap();
        let later = Clock::Frozen(now + then[0].as_i64().unwrap() * 1_000_000);
        let ctx = Context::new(TzSource::Bundled, Environ::tz("UTC"), later);
        result = error(with_context(ctx, || {
            update(&mut seq, &mut inputs, &transport)
        }));
        sent.extend(transport.outgoing());
    }
    let class = seq.record_class().clone();
    let records = G::list(seq.records().unwrap().iter().map(|r| {
        let value = |k| match class.get(r, k).unwrap() {
            Value::Float(v) => G::Float(v),
            Value::None => G::Null,
            _ => panic!("price"),
        };
        G::list([
            G::Int(instant_us(r.date_time().unwrap()).unwrap()),
            value(KEYS.raw),
            value(KEYS.gross),
            value(KWH),
        ])
    }));
    let raw = seq
        .key_to_raw_series(KEYS.gross, None, None, false)
        .unwrap();
    let arrays = if start.is_some() {
        G::list([optimizer(&raw, now, 3600), optimizer(&raw, now, 900)])
    } else {
        G::List(vec![])
    };
    G::list([
        G::from(id),
        G::Bool(enabled(id, config["provider"].as_str())),
        result,
        G::list(sent),
        G::list(waits.into_inner()),
        state
            .highest_orig_datetime
            .map_or(G::Null, |d| G::Int(instant_us(&d).unwrap())),
        state
            .update_datetime
            .map_or(G::Null, |d| G::Int(instant_us(&d).unwrap())),
        records,
        arrays,
    ])
}

/// The reference logs the rejected values, this port places and reasons.
const AKKUDOKTOR: [(&str, Option<&str>); 1] = [(
    "Date string invalid does not match any known formats.",
    Some("`start` at index 0 cannot be read (str of size 7)"),
)];
const SMARD: [(&str, Option<&str>); 10] = [
    (
        "SMARD request attempt 1/3 failed for https://www.smard.de/app/chart_data/4169/DE/index_quarterhour.json: EOS parity: fixture fails GET https://www.smard.de",
        Some(
            "SMARD request attempt 1/3 failed for https://www.smard.de: EOS parity: fixture fails GET https://www.smard.de",
        ),
    ),
    (
        "SMARD request attempt 2/3 failed for https://www.smard.de/app/chart_data/4169/DE/index_quarterhour.json: EOS parity: fixture fails GET https://www.smard.de",
        Some(
            "SMARD request attempt 2/3 failed for https://www.smard.de: EOS parity: fixture fails GET https://www.smard.de",
        ),
    ),
    (
        "SMARD request attempt 3/3 failed for https://www.smard.de/app/chart_data/4169/DE/index_quarterhour.json: EOS parity: fixture fails GET https://www.smard.de",
        Some(
            "SMARD request attempt 3/3 failed for https://www.smard.de: EOS parity: fixture fails GET https://www.smard.de",
        ),
    ),
    (
        "SMARD price schema change: 1 validation error for SmardChunk\nmeta_data\n  Field required [type=missing, input_value={'series': []}, input_type=dict]\n    For further information visit https://errors.pydantic.dev/2.14/v/missing",
        Some("SMARD price schema change: Field: meta_data\nError: Field required\nType: missing\n"),
    ),
    (
        "SMARD price schema change: 1 validation error for SmardChunk\n  Invalid JSON: EOF while parsing a list at line 1 column 1 [type=json_invalid, input_value=b'[', input_type=bytes]\n    For further information visit https://errors.pydantic.dev/2.14/v/json_invalid",
        Some(
            "SMARD price schema change: Field: \nError: Invalid JSON: EOF while parsing a list at line 1 column 1\nType: json_invalid\n",
        ),
    ),
    (
        "SMARD index schema change: 1 validation error for SmardIndex\n  Invalid JSON: EOF while parsing an object at line 1 column 1 [type=json_invalid, input_value=b'{', input_type=bytes]\n    For further information visit https://errors.pydantic.dev/2.14/v/json_invalid",
        Some(
            "SMARD index schema change: Field: \nError: Invalid JSON: EOF while parsing an object at line 1 column 1\nType: json_invalid\n",
        ),
    ),
    (
        "SMARD index schema change: 1 validation error for SmardIndex\ntimestamps\n  Field required [type=missing, input_value={}, input_type=dict]\n    For further information visit https://errors.pydantic.dev/2.14/v/missing",
        Some(
            "SMARD index schema change: Field: timestamps\nError: Field required\nType: missing\n",
        ),
    ),
    (
        "SMARD index schema change: 1 validation error for SmardIndex\n  Input should be an object [type=model_type, input_value=[], input_type=list]\n    For further information visit https://errors.pydantic.dev/2.14/v/model_type",
        Some(
            "SMARD index schema change: Field: \nError: Input should be an object\nType: model_type\n",
        ),
    ),
    (
        "SMARD index schema change: 1 validation error for SmardIndex\n  Input should be an object [type=model_type, input_value=None, input_type=NoneType]\n    For further information visit https://errors.pydantic.dev/2.14/v/model_type",
        Some(
            "SMARD index schema change: Field: \nError: Input should be an object\nType: model_type\n",
        ),
    ),
    (
        "SMARD price schema change: 1 validation error for SmardChunk\nseries.0.1\n  Input should be a valid number, unable to parse string as a number [type=float_parsing, input_value='text', input_type=str]\n    For further information visit https://errors.pydantic.dev/2.14/v/float_parsing",
        Some(
            "SMARD price schema change: Field: series -> 0 -> 1\nError: Input should be a valid number, unable to parse string as a number\nType: float_parsing\n",
        ),
    ),
];

/// The reference logs the start of the answer, this port the errors in it.
const TIBBER: [(&str, Option<&str>); 4] = [
    (
        "Tibber rejected the quarter-hourly priceInfo query (HTTP 200): {\"errors\":[{\"message\":\"one\"},{\"message\":\"two\"}]} - falling back to hourly today/tomorrow prices.",
        Some(
            "Tibber rejected the quarter-hourly priceInfo query (HTTP 200): one; two - falling back to hourly today/tomorrow prices.",
        ),
    ),
    (
        "Tibber rejected the quarter-hourly priceInfo query (HTTP 200): {\"data\":{\"viewer\":{\"homes\":[{\"id\":\"empty\"},{\"id\":\"active\",\"currentSubscription\":{\"priceInfoRange\":{\"nodes\":[{\"startsAt\":\"2024-12-09T23:00:00+00:00\",\"total\":1.2,\"energy\":null}]},\"priceInfo\":{\"today\":[{\"startsAt\":\"2024-12-10T00:00:00+00:00\",\"total\":-4.5,\"energy\":null},{\"startsAt\":\"2024-12-10T01:00:00+ - falling back to hourly today/tomorrow prices.",
        Some(
            "Tibber rejected the quarter-hourly priceInfo query (HTTP 200): an answer of 367 bytes without an error message - falling back to hourly today/tomorrow prices.",
        ),
    ),
    (
        "Tibber rejected the quarter-hourly priceInfo query (HTTP 503): {\"data\":{\"viewer\":{\"homes\":[{\"id\":\"empty\"},{\"id\":\"active\",\"currentSubscription\":{\"priceInfoRange\":{\"nodes\":[{\"startsAt\":\"2024-12-09T23:00:00+00:00\",\"total\":1.2,\"energy\":null}]},\"priceInfo\":{\"today\":[{\"startsAt\":\"2024-12-10T00:00:00+00:00\",\"total\":-4.5,\"energy\":null},{\"startsAt\":\"2024-12-10T01:00:00+ - falling back to hourly today/tomorrow prices.",
        Some(
            "Tibber rejected the quarter-hourly priceInfo query (HTTP 503): an answer of 355 bytes without an error message - falling back to hourly today/tomorrow prices.",
        ),
    ),
    (
        "Date string invalid does not match any known formats.",
        Some("`startsAt` at index 0 cannot be read (str of size 7)"),
    ),
];

#[test]
fn providers() -> Result<(), Error> {
    let mut report = Report::new();
    for (case, own) in [
        ("pricefeed/update_akkudoktor", &AKKUDOKTOR[..]),
        ("pricefeed/update_energycharts", &[]),
        ("pricefeed/update_smard", &SMARD),
        ("pricefeed/update_tibber", &TIBBER),
    ] {
        for call in &Case::load(case)?.own_messages(own)?.calls {
            let config: Json = serde_json::from_str(call.arg("config")?.as_str()?).unwrap();
            let fixtures = Fixtures::from_json(call.arg("fixtures")?.as_str()?).unwrap();
            let ctx = Context::new(
                TzSource::Bundled,
                Environ::tz("UTC"),
                Clock::Frozen(config["now"].as_i64().unwrap() * 1_000_000),
            );
            let name = call.arg("name")?.as_str()?;
            report.add(call.compare_result(with_context(ctx, || run(name, &config, &fixtures))));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn forecast() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pricefeed/forecast")?.calls {
        let history = call
            .arg("history")?
            .as_list()?
            .iter()
            .map(G::as_f64)
            .collect::<Result<Vec<_>, _>>()?;
        let predict = if call.arg("tibber")?.as_bool()? {
            tb::predict_missing_prices
        } else {
            priceabc::predict
        };
        let (count, rate) = (call.arg("count")?.as_i64()?, call.arg("rate")?.as_i64()?);
        let (result, logged) =
            eos_log::capture(eos_log::Level::Info, || predict(&history, count, rate));
        report.add(call.compare_result(G::list([
            result.map_or_else(|e| G::Str(e.py_str()), G::list),
            messages(logged),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn cache_hits_and_forced_refresh() {
    use eos_cache::{coreabc::Registry, filestore::set_tempdir};
    use std::{fs, path::Path};
    let folder =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("price-cache-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let now = 1_733_785_200_000_000;
    with_context(
        Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now)),
        || {
            let registry = Registry::new();
            set_tempdir(&registry, Some(folder.clone()));
            let start = datetime_in(now, "Europe/Berlin").unwrap();
            let class = elec_price_energy_charts_common_settings(&energy_charts_bidding_zones());
            let Value::Model(settings) = model_validate_json(&class, "{}", None).unwrap() else {
                panic!("settings")
            };
            let fixture = serde_json::json!([{
                "method": "GET",
                "url": "https://api.energy-charts.info/price",
                "status": 200,
                "headers": [],
                "body": include_str!("../../../../tests/testdata/elecpriceforecast_energycharts.json")
            }]);
            let transport = Fixtures::from_json(&fixture.to_string()).unwrap();
            let mut state = State::default();
            let mut inputs = PriceInputs {
                cache: Some(&registry),
                settings: &settings,
                timezone: "Europe/Berlin",
                start: Some(&start),
                hours: Some(48),
                force_update: false,
                fees: None,
                state: &mut state,
                wait: &|_| {},
            };
            let prices = ec::request_forecast(&mut inputs, None, &transport).unwrap();
            inputs.state.update_datetime = None;
            let cached = ec::request_forecast(&mut inputs, None, &transport).unwrap();
            assert_eq!(cached.price, prices.price);
            assert!(inputs.state.update_datetime.is_none());
            assert_eq!(transport.outgoing().len(), 1);
            inputs.force_update = true;
            ec::request_forecast(&mut inputs, None, &transport).unwrap();
            assert!(inputs.state.update_datetime.is_some());
            assert_eq!(transport.outgoing().len(), 2);
        },
    );
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn bounds_and_coverage() {
    let nested = b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[";
    assert!(matches!(ec::validate_data(nested),Err(e) if e.class=="NotSupported"));
    assert!(matches!(tb::validate_data(&[0xff], ""),Err(e) if e.class=="ValueError"));
    assert!(
        matches!(sm::validate_index(br#"{"timestamps":[999999999999999999999999999]}"#),Err(e) if e.class=="NotSupported")
    );
    // Neither the error nor the message about it quotes the answer.
    let (error, logged) = eos_log::capture(eos_log::Level::Debug, || {
        sm::validate_index(br#"{"timestamps":["A, input_type=str] 17 Bright Avenue"]}"#)
            .unwrap_err()
    });
    let refusal = "SMARD index schema change: Field: timestamps -> 0\nError: Input should be a valid integer, unable to parse \
                 string as an integer\nType: int_parsing\n";
    assert_eq!(error.message, refusal);
    assert_eq!(logged.last().unwrap().message, refusal);
    assert_eq!(
        sm::chunk_timestamps(&[10, 0, 10, 20, 30], 10, 20),
        vec![10, 20]
    );
    let stamps: Vec<_> = (0..12)
        .map(|h| h * 3_600_000_000)
        .chain((1..=4).map(|n| 11 * 3_600_000_000 + n * 900_000_000))
        .collect();
    assert_eq!(ec::coverage_resolution_seconds(&stamps), 900);
    assert_eq!(priceabc::resolution_seconds(&stamps), 3600);
    let midnight = 1_733_785_200_000_000;
    let last = midnight + 23 * 3_600_000_000;
    for hour in [13, 14] {
        let now = datetime_in(midnight + hour * 3_600_000_000, "Europe/Berlin").unwrap();
        assert_eq!(ec::complete(&now, last, 3600).unwrap(), hour == 13);
    }
}

#[test]
fn base() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pricefeed/base")?.calls {
        let index = call
            .arg("seconds")?
            .as_list()?
            .iter()
            .map(|v| v.as_i64().map(|s| s * 1_000_000))
            .collect::<Result<Vec<_>, _>>()?;
        let values = eos_data::series::Column::Float((0..index.len()).map(|n| n as f64).collect());
        let raw = Series::new(None, index, values);
        let (gross, logged) = eos_log::capture(eos_log::Level::Info, || {
            priceabc::apply_fees(&raw, None, &KEYS)
        });
        report.add(call.compare_result(G::list([
            G::Int(priceabc::resolution_seconds(&raw.index)),
            G::Int(ec::coverage_resolution_seconds(&raw.index)),
            match gross {
                Ok(gross) => G::list([G::list(gross.index), G::list(gross.values.as_floats())]),
                Err(e) => G::Str(e.py_str()),
            },
            messages(logged),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn metadata() -> Result<(), Error> {
    use eos_providersettings::seams::{PredictionProviderIds, ProviderKind};

    struct Registry;
    impl PredictionProviderIds for Registry {
        fn prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String> {
            assert_eq!(kind, ProviderKind::ElecPrice);
            [
                ak::PROVIDER_ID,
                ec::PROVIDER_ID,
                "ElecPriceFixed",
                "ElecPriceImport",
                "ElecPriceResidualLoad",
                sm::PROVIDER_ID,
                tb::PROVIDER_ID,
            ]
            .map(str::to_owned)
            .to_vec()
        }
    }

    let class = record_class();
    let mut report = Report::new();
    for call in &Case::load("pricefeed/metadata")?.calls {
        let descriptions = call
            .arg("descriptions")?
            .as_list()?
            .iter()
            .map(|s| s.as_str().map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()?;
        let keys = class.keys_from_descriptions(&descriptions, 1.0).unwrap();
        report.add(call.compare_result(G::list([
            G::list(eos_pricefeed::elecprice::elecprice_provider_ids(&Registry)),
            G::list(class.record_keys()),
            G::list(class.record_keys_writable()),
            G::list(keys.into_iter().map(|k| k.map_or(G::Null, G::Str))),
        ])));
    }
    report.finish();
    Ok(())
}

/// `ElecPriceEnergyCharts._update_data` checks the start before it drops the prices of the
/// former market.
#[test]
fn prices_of_another_market_stay_without_a_start() {
    let schema = elec_price_energy_charts_common_settings(&energy_charts_bidding_zones());
    let Value::Model(settings) = model_validate_json(&schema, "{}", None).unwrap() else {
        panic!("settings")
    };
    let mut seq = DataSequence::new(record_class(), ec::PROVIDER_ID);
    let stamp = datetime_utc(1_733_785_200_000_000).unwrap();
    seq.update_value(&stamp, vec![(KEYS.raw.into(), Value::Float(1e-4))])
        .unwrap();
    let mut state = State::default();
    state.source.updated("AT", true);
    for (start, held) in [(None, 1), (Some(&stamp), 0)] {
        let mut inputs = PriceInputs {
            cache: None,
            settings: &settings,
            timezone: "Europe/Berlin",
            start,
            hours: Some(48),
            force_update: false,
            fees: None,
            state: &mut state,
            wait: &|_| {},
        };
        ec::update(&mut seq, &mut inputs, &Fixtures::new(vec![])).expect_err("no answer");
        let raw = seq.key_to_raw_series(KEYS.raw, None, None, true).unwrap();
        assert_eq!(raw.len(), held);
    }
}
