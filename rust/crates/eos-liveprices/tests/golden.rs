//! Replay several updates in a row through the registry: what the providers keep between
//! them, e.g. the market of the stored prices and the pause after a source outage.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_data::{
    measurement::Measurement,
    timestamp::{datetime_in, instant_us},
};
use eos_liveprices::register;
use eos_parity::{Case, Error, Report, Value as G};
use eos_prediction::{Inputs, Prediction};
use eos_pricefeed::{elecpriceabc, priceabc::PriceKeys};
use eos_pydantic::value::{Dict, Value};
use eos_requests::Fixtures;
use eos_tarifffeed::feedintariff;
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    datetime::DateTime,
    tzdb::TzSource,
};
use serde_json::{Value as Json, json};
use support::World;

const ZONE: &str = "Europe/Berlin";
const PROVIDERS: [&str; 9] = [
    "ElecPriceAkkudoktor",
    "ElecPriceEnergyCharts",
    "ElecPriceSMARD",
    "ElecPriceTibber",
    "FeedInTariffAkkudoktor",
    "FeedInTariffDvhubOnline",
    "FeedInTariffEnergyCharts",
    "FeedInTariffSMARD",
    "FeedInTariffTibber",
];

fn berlin(seconds: i64) -> DateTime {
    datetime_in(seconds * 1_000_000, ZONE).unwrap()
}

fn keys(id: &str) -> PriceKeys {
    if id.starts_with("ElecPrice") {
        elecpriceabc::KEYS
    } else {
        feedintariff::KEYS
    }
}

/// The settings of a step under the names of the recorder.
fn settings(step: &Json) -> Json {
    let mut merged = json!({});
    for (key, value) in step["set"].as_object().into_iter().flatten() {
        let path = match key.as_str() {
            "elecprice" => "elecprice/provider",
            "elecprice_zone" => "elecprice/energycharts/bidding_zone",
            "filter_id" => "elecprice/smard/filter_id",
            "region" => "elecprice/smard/region",
            "feedintariff" => "feedintariff/provider",
            "feedintariff_zone" => "feedintariff/energycharts/bidding_zone",
            "dvhub_zone" => "feedintariff/dvhubonline/zone",
            "direct" => "feedintariff/direct_marketing_enabled",
            "hours" => "prediction/hours",
            "fees" => {
                merged["elecfee"] = json!({"provider": "ElecFeeFixed", "elecfeefixed": value});
                continue;
            }
            _ => panic!("unknown setting {key}"),
        };
        let mut target = &mut merged;
        for part in path.split('/') {
            target = &mut target[part];
        }
        *target = value.clone();
    }
    merged
}

fn replay(steps: &[Json]) -> G {
    let world = World::new("price-sequence");
    let folder = |name: &str| (name.to_owned(), world.text.clone());
    let mut config = world
        .config(
            vec![folder("EOS_DIR"), folder("EOS_CONFIG_DIR")],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    let merge = |config: &mut eos_config::config::ConfigEos, settings: &Json| {
        let Value::Dict(settings) = eos_coremodel::pyjson::loads(&settings.to_string()).unwrap()
        else {
            panic!("settings")
        };
        config.merge_settings_from_dict(&settings).unwrap();
    };
    merge(
        &mut config,
        &json!({
            "general": {"timezone_override": ZONE},
            "prediction": {"hours": 4},
            "elecprice": {"tibber": {"access_token": "fixture"}},
        }),
    );
    let mut measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
    let mut prediction = Prediction::new(&config).unwrap();
    // Earlier updates left these prices and their end.
    for past in steps[0]["history"].as_array().into_iter().flatten() {
        let first = past[1].as_i64().unwrap();
        let count = past[2].as_i64().unwrap();
        let id = past[0].as_str().unwrap();
        prediction
            .set_updater(id, move |u| {
                for hour in 0..count {
                    let price = Value::Float(0.0001 + (hour % 24) as f64 / 1e6);
                    let values = vec![(keys(u.id).raw.into(), price)];
                    let sequence = &mut u.base.sequence;
                    sequence.update_value(&berlin(first + hour * 3600), values)?;
                }
                *u.highest_orig_datetime = Some(berlin(first + (count - 1) * 3600));
                Ok(())
            })
            .unwrap();
        let (cache, transport) = (Registry::new(), Fixtures::new(Vec::new()));
        let mut inputs = Inputs::new(&config, &mut measurement, None, &cache, &transport);
        prediction
            .update_provider(id, &mut inputs, true, false)
            .unwrap();
    }
    register(&mut prediction, None).unwrap();
    G::list(steps.iter().enumerate().map(|(i, step)| {
        merge(&mut config, &settings(step));
        let transport = Fixtures::from_json(&step["fixtures"].to_string()).unwrap();
        let start = berlin(step["start"].as_i64().unwrap());
        let from = step["from"].as_i64().unwrap() * 1_000_000;
        let mut sent = 0;
        let mut results = Vec::new();
        let enabled: Vec<String> = prediction
            .enabled_provider_ids(&config)
            .into_iter()
            .map(str::to_owned)
            .collect();
        for id in enabled {
            // The recorder has no file cache.
            let cache = Registry::new();
            let files = world.root.join(format!("cache-{i}-{id}"));
            std::fs::create_dir(&files).unwrap();
            set_tempdir(&cache, Some(files));
            let mut inputs =
                Inputs::new(&config, &mut measurement, Some(&start), &cache, &transport);
            inputs.wait = &|_| {};
            let force = step["force"].as_bool().unwrap_or(false);
            let micros = step["micros"].as_i64().unwrap_or(0);
            let clock = Clock::Frozen(step["now"].as_i64().unwrap() * 1_000_000 + micros);
            let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), clock);
            let (result, entries) = eos_log::capture(eos_log::Level::Info, || {
                with_context(context, || {
                    prediction.update_provider(&id, &mut inputs, false, force)
                })
            });
            // The recorder has no file cache, and calls the provider itself, not the energy
            // management that logs its failure.
            let entries = entries
                .into_iter()
                .filter(|e| !["core.ems", "core.cache"].contains(&e.module));
            let messages = G::list(entries.map(|e| {
                G::list([
                    G::from(e.level.name()),
                    G::from(e.module),
                    G::Str(e.message),
                ])
            }));
            if !PROVIDERS.contains(&id.as_str()) {
                result.unwrap();
                continue;
            }
            let outgoing = transport.outgoing().split_off(sent);
            sent += outgoing.len();
            let highest = prediction
                .highest_orig_datetime(&id)
                .map_or(G::Null, |dt| G::Int(instant_us(dt).unwrap()));
            let keys = keys(&id);
            let sequence = &mut prediction.provider_by_id(&id).unwrap().sequence;
            let class = sequence.record_class().clone();
            let rows: Vec<G> = sequence
                .records()
                .unwrap()
                .iter()
                .filter_map(|record| {
                    let stamp = instant_us(record.date_time().unwrap()).unwrap();
                    let value = |key| match class.get(record, key).unwrap() {
                        Value::Float(v) => G::Float(v),
                        Value::None => G::Null,
                        other => panic!("{other:?}"),
                    };
                    (stamp >= from)
                        .then(|| G::list([G::Int(stamp), value(keys.raw), value(keys.gross)]))
                })
                .collect();
            results.push(G::map([
                ("provider", G::from(id.as_str())),
                (
                    "error",
                    result.err().map_or(G::Null, |e| {
                        G::list([G::Str(e.class.clone()), G::Str(e.py_str())])
                    }),
                ),
                ("messages", messages),
                ("outgoing", G::list(outgoing)),
                ("highest", highest),
                ("records", G::Int(sequence.len() as i64)),
                ("rows", G::list(rows)),
            ]));
        }
        assert!(transport.unanswered().is_empty());
        G::list(results)
    }))
}

#[test]
fn price_sequence() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pricesequence/price_sequence")?
        .own_messages(&[])?
        .calls
    {
        let steps: Vec<Json> = serde_json::from_str(call.arg("steps")?.as_str()?).unwrap();
        // Every update sets the clock of its step.
        let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
        report.add(call.compare_result(with_context(context, || replay(&steps))));
    }
    report.finish();
    Ok(())
}
