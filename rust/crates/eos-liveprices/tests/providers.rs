//! Exercise the real prediction registry, settings and file cache offline.
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use eos_cache::{coreabc::Registry, filestore::set_tempdir};
use eos_config::config::ConfigEos;
use eos_data::{
    measurement::Measurement,
    series::{Column, Series},
    timestamp::{datetime_in, instant_us},
};
use eos_liveprices::{PriceModels, register_with_models};
use eos_numeric::py::modulo_int;
use eos_prediction::{Inputs, Prediction};
use eos_pricefeed::elecpriceabc::KEYS;
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Fixture, FixtureAnswer, Fixtures};
use eos_residualload::engine::Background;
use eos_tarifffeed::feedintariff::{GROSS_KEY, RAW_KEY};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    tzdb::TzSource,
};
use serde_json::json;
use support::World;

const START: i64 = 1_733_785_200_000_000; // 2024-12-10, local midnight in Berlin
const QUARTER: i64 = 900_000_000;
const ENERGY: &str = "https://api.energy-charts.info/price";
const SMARD: &str = "https://www.smard.de/app/chart_data/4169/DE";
const MODEL: &str = "https://www.smard.de/app/chart_data/4169/DE-LU/index_hour.json";

fn at<T>(seconds: i64, run: impl FnOnce() -> T) -> T {
    with_context(
        Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(START + seconds * 1_000_000),
        ),
        run,
    )
}

struct Run {
    config: ConfigEos,
    measurement: Measurement,
    prediction: Prediction,
    models: PriceModels,
    cache: Registry,
    transport: Fixtures,
    _world: World,
}

impl Run {
    fn new(fixtures: Vec<Fixture>, background: Option<Background>) -> Self {
        let world = World::new("live-prices");
        let mut config = world
            .config(
                vec![
                    ("EOS_DIR".into(), world.text.clone()),
                    ("EOS_CONFIG_DIR".into(), world.text.clone()),
                ],
                Dict::new(),
                &Dict::new(),
            )
            .unwrap();
        config
            .set_nested_value("general/timezone_override", &Value::from("Europe/Berlin"))
            .unwrap();
        config
            .set_nested_value("prediction/hours", &Value::from(48))
            .unwrap();
        let measurement = Measurement::new(config.section("measurement").unwrap(), &[]).unwrap();
        let mut prediction = Prediction::new(&config).unwrap();
        let models = register_with_models(&mut prediction, background).unwrap();
        let cache = Registry::new();
        set_tempdir(&cache, Some(world.root.clone()));
        Self {
            config,
            measurement,
            prediction,
            models,
            cache,
            transport: Fixtures::new(fixtures),
            _world: world,
        }
    }

    fn set(&mut self, path: &str, value: impl Into<Value>) {
        self.config.set_nested_value(path, &value.into()).unwrap();
    }

    fn update(&mut self, id: &str, force: bool) -> eos_data::Result<()> {
        let start = datetime_in(START, "Europe/Berlin")?;
        let mut inputs = Inputs::new(
            &self.config,
            &mut self.measurement,
            Some(&start),
            &self.cache,
            &self.transport,
        );
        inputs.wait = &|_| {};
        self.prediction
            .update_provider(id, &mut inputs, false, force)
    }

    fn values(&mut self, key: &str) -> Vec<f64> {
        self.prediction
            .key_to_raw_series(
                &self.config,
                key,
                Some(&datetime_in(START, "Europe/Berlin").unwrap()),
                None,
                true,
            )
            .unwrap()
            .values
            .as_floats()
    }

    fn fetched(&mut self, id: &str) -> Option<i64> {
        self.prediction
            .provider_by_id(id)
            .unwrap()
            .update_datetime
            .as_ref()
            .map(|d| instant_us(d).unwrap())
    }
}

fn price(slot: i64) -> f64 {
    let quarter = modulo_int(slot, 672).unwrap();
    match (quarter / 96, quarter % 96) {
        (5.., 44..=55) => -10.0,
        (_, 28..=39 | 68..=79) => 120.0,
        (5.., _) => 60.0,
        _ => 75.0,
    }
}

fn energy() -> Fixture {
    let times: Vec<_> = (0..96).map(|i| (START + i * QUARTER) / 1_000_000).collect();
    let prices: Vec<_> = (0..96).map(price).collect();
    Fixture::reply("GET", ENERGY, 200, json!({
        "license_info":"CC BY","unit":"EUR/MWh","deprecated":false,"price":prices,"unix_seconds":times
    }).to_string().as_bytes())
}

fn energy_with_fees() -> Run {
    let mut run = Run::new(vec![energy()], None);
    run.set("elecprice/provider", "ElecPriceEnergyCharts");
    run.set("feedintariff/provider", "FeedInTariffEnergyCharts");
    run.set("elecfee/provider", "ElecFeeImport");
    let fees = run
        .prediction
        .selected_sequence(&run.config, "elecfee")
        .unwrap();
    for slot in 0..=192 {
        fees.update_value(
            &datetime_in(START + slot * QUARTER, "Europe/Berlin").unwrap(),
            vec![
                ("elecfee_consumption_amt_wh".into(), Value::Float(0.00005)),
                ("elecfee_consumption_percent_amt".into(), Value::Float(19.0)),
                ("elecfee_feedin_amt_wh".into(), Value::Float(0.00001)),
                ("elecfee_feedin_percent_amt".into(), Value::Float(5.0)),
            ],
        )
        .unwrap();
    }
    run
}

#[test]
fn retained_leap_year_and_48_hour_quarter_hour_forecast_with_shared_fees() {
    at(0, || {
        let mut run = energy_with_fees();
        run.set("prediction/historic_hours", 366 * 24);
        let slots = 366 * 96;
        let history = Series::new(
            None,
            (-slots - 1..0).map(|i| START + i * QUARTER).collect(),
            Column::Float((-slots - 1..0).map(|i| price(i) / 1e6).collect()),
        );
        run.prediction
            .selected_sequence(&run.config, "elecprice")
            .unwrap()
            .key_from_series(KEYS.raw, &history)
            .unwrap();
        run.update("ElecPriceEnergyCharts", false).unwrap();
        let seq = run
            .prediction
            .selected_sequence(&run.config, "elecprice")
            .unwrap();
        assert_eq!(
            instant_us(&seq.min_datetime().unwrap().unwrap()).unwrap(),
            START - slots * QUARTER
        );
        let raw = run.values(KEYS.raw);
        let gross = run.values(KEYS.gross);
        assert_eq!(raw.len(), 193);
        assert_eq!(gross.len(), 193);
        assert_eq!(raw[0], price(0) / 1e6);
        // The history ends with the last published slot (95), the forecast continues it.
        for (i, &v) in raw[96..].iter().enumerate() {
            assert!((v - price(96 + i as i64) / 1e6).abs() < 1e-12);
        }
        assert!(raw.iter().all(|v| v.is_finite()));
        for (price, total) in raw.iter().zip(gross) {
            assert_eq!(total, (price + 0.00005) * 119.0 / 100.0);
        }
        // Run the same full history through the tariff's own forecast.
        run.prediction
            .selected_sequence(&run.config, "feedintariff")
            .unwrap()
            .key_from_series(RAW_KEY, &history)
            .unwrap();
        run.update("FeedInTariffEnergyCharts", false).unwrap();
        assert_eq!(run.values(RAW_KEY), raw);
        for id in ["ElecPriceEnergyCharts", "FeedInTariffEnergyCharts"] {
            let window = run.models.training(id, &run.config).unwrap();
            assert_eq!(window.end_us, START + 95 * QUARTER);
            assert_eq!(window.start_us, START - (35 - 1) * 96 * QUARTER);
            assert_eq!(window.samples, 35 * 96);
            assert_eq!(window.seasonal_period, Some(672));
            assert_eq!(window.forecast_slots, 97);
        }
        let net = run.values(GROSS_KEY);
        assert_eq!(net.len(), raw.len());
        for (price, total) in raw.iter().zip(net) {
            assert_eq!(total, price * 95.0 / 100.0 - 0.00001);
        }
        assert_eq!(run.transport.outgoing().len(), 2);
    });
}

#[test]
fn direct_marketing_reprices_the_mirrored_horizon() {
    at(0, || {
        let mut run = energy_with_fees();
        run.set("feedintariff/direct_marketing_enabled", true);
        run.update("ElecPriceEnergyCharts", false).unwrap();
        let raw = run.values(KEYS.raw);
        run.update("FeedInTariffEnergyCharts", false).unwrap();
        assert_eq!(run.transport.outgoing().len(), 1);
        assert_eq!(run.values(RAW_KEY), raw[..192]);
        let net = run.values(GROSS_KEY);
        assert_eq!(net.len(), 192);
        for (price, total) in raw.iter().zip(net) {
            assert_eq!(total, price * 95.0 / 100.0 - 0.00001);
        }
    });
}

fn smard() -> Vec<Fixture> {
    let stamp = START / 1000;
    let rows: Vec<_> = (0..96)
        .map(|i| json!([stamp + i * QUARTER / 1000, price(i)]))
        .collect();
    vec![
        Fixture::reply(
            "GET",
            &format!("{SMARD}/index_quarterhour.json"),
            200,
            json!({"timestamps":[stamp]}).to_string().as_bytes(),
        ),
        Fixture::reply(
            "GET",
            &format!("{SMARD}/4169_DE_quarterhour_{stamp}.json"),
            200,
            json!({"meta_data":{"version":1,"created":stamp - 12_000},"series":rows})
                .to_string()
                .as_bytes(),
        ),
    ]
}

#[test]
fn smard_tariff_reuses_the_purchase_request_and_its_creation_time() {
    at(0, || {
        let mut run = Run::new(smard(), None);
        run.set("feedintariff/provider", "FeedInTariffSMARD");
        run.set("elecprice/provider", "ElecPriceSMARD");
        run.update("FeedInTariffSMARD", false).unwrap();
        assert_eq!(run.fetched("FeedInTariffSMARD"), None);
        assert_eq!(run.fetched("ElecPriceSMARD"), Some(START - 12_000_000));
        run.update("ElecPriceSMARD", false).unwrap();
        assert_eq!(run.transport.outgoing().len(), 2);
        assert_eq!(run.values(RAW_KEY), run.values(KEYS.raw));
        run.update("FeedInTariffSMARD", true).unwrap();
        assert_eq!(run.transport.outgoing().len(), 4);
    });
}

#[test]
fn borrowed_model_refresh_observes_backoff_and_keeps_ets_prices() {
    at(0, || {
        let mut fixtures = smard();
        fixtures.push(Fixture::reply("GET", MODEL, 429, b""));
        let mut run = Run::new(fixtures, None);
        run.set("elecprice/provider", "ElecPriceResidualLoad");
        for (elapsed, expected) in [(0, 1), (300, 1), (1800, 2)] {
            at(elapsed, || run.update("ElecPriceResidualLoad", false)).unwrap();
            assert_eq!(
                run.transport
                    .outgoing()
                    .iter()
                    .filter(|url| url.ends_with(MODEL))
                    .count(),
                expected
            );
            assert_eq!(run.values(KEYS.gross).len(), 193);
        }
    });
}

#[test]
fn a_silent_fallback_source_pauses_the_residual_load_requests() {
    at(0, || {
        let mut fixtures = smard();
        fixtures.push(Fixture::reply("GET", MODEL, 429, b""));
        fixtures.push(Fixture {
            answer: FixtureAnswer::Error("connection".into()),
            ..Fixture::reply("GET", ENERGY, 200, b"")
        });
        let mut run = Run::new(fixtures, None);
        run.set("elecprice/provider", "ElecPriceResidualLoad");
        // From 14:00 on the prices of tomorrow are missing, so Energy-Charts is asked too:
        // three attempts, and none for 15 minutes.
        let afternoon = 15 * 3600;
        for (elapsed, attempts) in [(0, 3), (899, 3), (901, 6)] {
            at(afternoon + elapsed, || {
                run.update("ElecPriceResidualLoad", false)
            })
            .unwrap();
            let urls = run.transport.outgoing();
            let asked = urls.iter().filter(|url| url.contains(ENERGY)).count();
            assert_eq!(asked, attempts, "{elapsed}");
        }
    });
}

fn market_fixtures() -> Vec<Fixture> {
    let today: Vec<_> = (0..96).map(|i| json!({
        "startsAt": datetime_in(START+i*QUARTER, "Europe/Berlin").unwrap().to_iso8601_string().unwrap(),
        "energy": price(i)/1000.0, "total": (price(i)+50.0)/1000.0
    })).collect();
    let tibber = json!({"data":{"viewer":{"homes":[{"id":"home","currentSubscription":{"priceInfo":{"today":today}}}]}}});
    let dvhub = json!({"data": (0..96).map(|i| json!({"ts":(START+i*QUARTER)/1_000_000,"price":price(i)})).collect::<Vec<_>>()});
    vec![
        energy(),
        Fixture::reply(
            "GET",
            "https://api.akkudoktor.net/prices",
            200,
            include_bytes!("../../../../tests/testdata/elecpriceforecast_akkudoktor_1.json"),
        ),
        Fixture::reply(
            "POST",
            "https://api.tibber.com/v1-beta/gql",
            200,
            tibber.to_string().as_bytes(),
        ),
        Fixture::reply(
            "GET",
            "https://dvhub.online/api/prices",
            200,
            dvhub.to_string().as_bytes(),
        ),
    ]
}

#[test]
fn tariff_cache_preserves_fetch_time_until_force_or_expiry() {
    at(0, || {
        let mut run = Run::new(market_fixtures(), None);
        run.set("elecprice/tibber/access_token", "fixture-token");
        for (id, first) in [
            ("FeedInTariffEnergyCharts", 75.0 / 1e6),
            ("FeedInTariffTibber", 0.075 / 1000.0),
            ("FeedInTariffAkkudoktor", 92.85 / 1e6),
            ("FeedInTariffDvhubOnline", 75.0 / 1e6),
        ] {
            run.set("feedintariff/provider", id);
            let before = run.transport.outgoing().len();
            // The hour of the cache file is inclusive.
            for (elapsed, force, requests, fetched) in [
                (0, false, 1, 0),
                (300, false, 1, 0),
                (600, true, 2, 600),
                (3600, false, 2, 600),
                (4201, false, 3, 4201),
            ] {
                at(elapsed, || run.update(id, force)).unwrap();
                assert_eq!(
                    run.transport.outgoing().len() - before,
                    requests,
                    "{id} at {elapsed}"
                );
                assert_eq!(run.fetched(id), Some(START + fetched * 1_000_000), "{id}");
                assert_eq!(run.values(GROSS_KEY)[0], first);
            }
        }
        run.set("elecprice/provider", "ElecPriceTibber");
        run.update("ElecPriceTibber", false).unwrap();
        assert_eq!(run.values(KEYS.raw)[0], 0.125 / 1000.0);
        run.set("elecprice/provider", "ElecPriceAkkudoktor");
        run.update("ElecPriceAkkudoktor", false).unwrap();
        assert_eq!(run.values(KEYS.raw)[0], 9.29 / 100_000.0);
        assert!(run.transport.unanswered().is_empty());
    });
}

#[test]
fn another_market_is_requested_at_once_past_the_cache() {
    at(0, || {
        let mut run = Run::new(vec![energy()], None);
        let id = "FeedInTariffEnergyCharts";
        run.set("feedintariff/provider", id);
        // The cached answer of a market does not serve the next one, nor its own return.
        for (i, zone) in ["DE-LU", "FR", "AT", "DE-LU"].into_iter().enumerate() {
            run.set("feedintariff/energycharts/bidding_zone", zone);
            for _ in 0..2 {
                run.update(id, false).unwrap();
                let calls = run.transport.outgoing();
                assert_eq!(calls.len(), i + 1);
                assert!(calls[i].contains(&format!("bzn={zone}&")));
            }
        }
    });
}

#[test]
fn a_tariff_updated_alone_does_not_mirror_the_market_before() {
    at(0, || {
        let mut run = energy_with_fees();
        run.set("feedintariff/direct_marketing_enabled", true);
        run.update("ElecPriceEnergyCharts", false).unwrap();
        run.set("elecprice/energycharts/bidding_zone", "FR");
        run.set("feedintariff/energycharts/bidding_zone", "FR");
        run.update("FeedInTariffEnergyCharts", false).unwrap();
        // The purchase prices are of DE-LU until their next update.
        let calls = run.transport.outgoing();
        assert_eq!(calls.len(), 2);
        assert!(calls[1].contains("bzn=FR&"));
    });
}

#[test]
fn a_mirrored_market_is_requested_when_the_tariff_fetches_again() {
    at(0, || {
        let mut run = Run::new(vec![energy()], None);
        run.set("elecprice/provider", "ElecPriceEnergyCharts");
        run.set("elecprice/energycharts/bidding_zone", "AT");
        run.update("ElecPriceEnergyCharts", false).unwrap();
        let id = "FeedInTariffEnergyCharts";
        run.set("feedintariff/provider", id);
        for (zone, direct, requests) in [
            ("DE-LU", false, 2),
            ("FR", false, 3),
            // The prices of AT are mirrored, the last answer in the cache is of FR.
            ("AT", true, 3),
            ("AT", false, 4),
        ] {
            run.set("feedintariff/energycharts/bidding_zone", zone);
            run.set("feedintariff/direct_marketing_enabled", direct);
            run.update(id, false).unwrap();
            assert_eq!(run.transport.outgoing().len(), requests, "{zone} {direct}");
        }
        assert!(run.transport.outgoing()[3].contains("bzn=AT&"));
    });
}

#[test]
fn invalid_answer_is_not_cached_and_parse_errors_keep_the_fetch_time() {
    at(0, || {
        let id = "FeedInTariffEnergyCharts";
        let mut run = Run::new(vec![Fixture::reply("GET", ENERGY, 200, b"{}")], None);
        run.set("feedintariff/provider", id);
        assert!(run.update(id, false).unwrap_err().is_value_error());
        assert_eq!(run.fetched(id), None);
        run.transport = Fixtures::new(vec![Fixture::reply("GET", ENERGY, 200,
            br#"{"license_info":"","unit":"EUR/MWh","deprecated":false,"price":[],"unix_seconds":[]}"#)]);
        let error = run.update(id, false).unwrap_err();
        assert_eq!(
            error.message,
            "No Energy-Charts feed-in tariff data available"
        );
        assert_eq!(run.fetched(id), Some(START));
        assert!(run.prediction.highest_orig_datetime(id).is_none());
        run.transport = Fixtures::new(vec![energy()]);
        run.update(id, true).unwrap();
        assert_eq!(run.values(GROSS_KEY).len(), 193);
    });
}

#[test]
fn owned_model_transport_runs_separately_from_the_published_price_fetch() {
    use eos_requests::{Pools, PreparedRequest, Reply, Timeout, Transport};
    use std::{
        sync::{Arc, mpsc},
        time::Duration,
    };

    struct Worker(mpsc::Sender<String>);
    impl Transport for Worker {
        fn send(
            &self,
            pools: &mut Pools,
            request: &PreparedRequest,
            timeout: &Timeout,
        ) -> eos_requests::Result<Reply> {
            self.0.send(request.url.clone()).unwrap();
            Fixtures::new(vec![Fixture::reply("GET", MODEL, 429, b"")])
                .send(pools, request, timeout)
        }
    }
    at(0, || {
        let (sender, receiver) = mpsc::channel();
        let mut run = Run::new(smard(), Some(Arc::new(Worker(sender))));
        run.set("elecprice/provider", "ElecPriceResidualLoad");
        run.update("ElecPriceResidualLoad", false).unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(5)).unwrap(),
            MODEL
        );
        assert_eq!(run.transport.outgoing().len(), 2);
        assert_eq!(run.values(KEYS.gross).len(), 193);
    });
}

#[test]
fn sparse_publication_is_rejected_before_it_can_poison_history() {
    at(0, || {
        let id = "ElecPriceEnergyCharts";
        let reply = json!({
            "license_info":"CC BY", "unit":"EUR/MWh", "deprecated":false,
            "price":[75.0,95.0], "unix_seconds":[0,START / 1_000_000]
        });
        let mut run = Run::new(
            vec![Fixture::reply(
                "GET",
                ENERGY,
                200,
                reply.to_string().as_bytes(),
            )],
            None,
        );
        run.set("elecprice/provider", id);
        assert_eq!(run.update(id, false).unwrap_err().class, "NotSupported");
        assert!(run.prediction.highest_orig_datetime(id).is_none());
        assert_eq!(run.prediction.provider_by_id(id).unwrap().sequence.len(), 0);
    });
}

#[test]
fn akkudoktor_distinguishes_an_unset_location_zone_from_explicit_utc() {
    at(0, || {
        let id = "ElecPriceAkkudoktor";
        let mut run = Run::new(market_fixtures(), None);
        run.set("elecprice/provider", id);
        run.set("general/timezone_override", Value::None);
        run.set("general/latitude", Value::Float(0.0));
        run.update(id, false).unwrap();
        assert!(run.transport.outgoing()[0].ends_with("tz=None"));
        run.set("general/timezone_override", "UTC");
        run.update(id, false).unwrap();
        assert!(run.transport.outgoing()[1].ends_with("tz=UTC"));
    });
}

#[test]
fn covered_horizons_clear_training_and_repeat_a_short_history_hourly() {
    at(0, || {
        let mut run = Run::new(smard(), None);
        let id = "ElecPriceResidualLoad";
        run.set("elecprice/provider", id);
        run.set("prediction/hours", 12);
        run.update(id, false).unwrap();
        assert_eq!(run.transport.outgoing().len(), 2);
        assert!(run.transport.unanswered().is_empty());
        assert!(run.models.training(id, &run.config).is_none());
        assert_eq!(run.values(KEYS.gross).len(), 96);

        let mut run = energy_with_fees();
        for id in ["ElecPriceEnergyCharts", "FeedInTariffEnergyCharts"] {
            run.set("prediction/hours", 48);
            run.update(id, false).unwrap();
            let fit = run.models.training(id, &run.config).unwrap();
            assert_eq!(fit.samples, 96);
            assert!(fit.training_rmse_wh.is_some_and(|x| x > 0.0));
            run.set("prediction/hours", 12);
            // Until the next fetch, never label the old fit with new settings.
            assert!(run.models.training(id, &run.config).is_none());
            let before = run.transport.outgoing().len();
            // One day of history: 35 days again, once for the new horizon, then once per hour
            // of the request cache.
            for (elapsed, requests) in [(60, 1), (3601, 1), (3660, 1), (3661, 2)] {
                at(elapsed, || run.update(id, false)).unwrap();
                let sent = run.transport.outgoing().len() - before;
                assert_eq!(sent, requests, "{id} at {elapsed}");
            }
            assert!(run.models.training(id, &run.config).is_none());
        }
    });
}
