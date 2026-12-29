//! Exercise the real service, HTTP handlers, worker queue and retention job
//! with a forecast provider held mid-update. No sockets or external services.

use super::{Application, Dict, Logger, Notifications, Pins, Request, Service, Settings, support};
use crate::{admin, lifecycle, worker::Worker};
use eos_http::{
    app::{App, ResponseModel},
    encode::render_reply,
    eosredirect::SettingsSource,
    eosroutes::ROUTES,
    log::MemoryLog,
    parity::instant_us,
    response::Response,
    retention::JobFn,
};
use serde_json::Value as Json;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::{oneshot, watch};

const PLAN: &str = "/v1/energy-management/plan";
const CONFIG: &str = "/v1/config";
const SOLUTION: &str = "/v1/energy-management/optimization/solution";
const RESTART: &str = "/v1/admin/server/restart";
/// Longer than anything takes that does not hang.
const LONG: Duration = Duration::from_secs(20);
const READS: [&str; 8] = [
    "/v1/health",
    CONFIG,
    PLAN,
    SOLUTION,
    "/v1/energy-management/optimization/solution/OHMRAKEL42",
    "/v1/energy-management/thermal-plan",
    "/v1/measurement/keys",
    "/v1/prediction/keys",
];

fn request(method: &str, target: &str, body: &str) -> Request {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    Request {
        method: method.into(),
        path: path.into(),
        query_string: query.as_bytes().into(),
        headers: vec![(b"content-type".to_vec(), b"application/json".to_vec())],
        body: body.as_bytes().into(),
        ..Request::default()
    }
}

fn recorded(exchange: &Json) -> Request {
    let input = &exchange["request"];
    request(
        input["method"].as_str().unwrap(),
        input["target"].as_str().unwrap(),
        input["body"]["text"].as_str().unwrap(),
    )
}

async fn read(app: &App, path: &str) -> Response {
    tokio::time::timeout(LONG, app.handle(request("GET", path, "")))
        .await
        .unwrap_or_else(|_| panic!("GET {path} waited for the owner"))
}

fn json(response: &Response) -> Json {
    serde_json::from_slice(&response.body).unwrap()
}

// Compare the published responses to direct owner dispatch, including all
// headers and the per-request problem documents before the first plan.
async fn check_routes(
    owner: &Worker<Application>,
    app: &App,
    plan_status: u16,
) -> BTreeMap<&'static str, Response> {
    let mut replies = BTreeMap::new();
    for path in READS {
        let response = read(app, path).await;
        let row = ROUTES
            .iter()
            .find(|row| row.0 == "GET" && row.1 == path)
            .unwrap();
        let reply = owner
            .call(move |state| {
                if path == "/v1/health" {
                    let slot = state.settings.borrow().slot_seconds;
                    return admin::probe(
                        state.ems.run_times(),
                        state.started.clone(),
                        crate::startup::EOS_VERSION.into(),
                        state.pins.clone(),
                        move || slot,
                    )();
                }
                state.handle(row, request("GET", path, ""))
            })
            .await
            .unwrap();
        let mut direct = reply
            .and_then(|r| render_reply(r, &ResponseModel::None, row.2))
            .unwrap_or_else(|raised| app.raised(&raised, &request("GET", path, "")));
        // The owner publishes identity bytes. Only the HTTP layer knows that
        // large data reads also have a negotiated Zstandard representation.
        if !matches!(path, CONFIG | "/v1/health")
            && direct.status == 200
            && direct.body.len() >= 4096
        {
            direct
                .headers
                .push(("vary".into(), b"Accept-Encoding".to_vec()));
        }
        assert_eq!(response, direct, "{path}");
        assert_eq!(
            response.status,
            if path.starts_with("/v1/energy-management/") {
                plan_status
            } else {
                200
            }
        );
        replies.insert(path, response);
    }
    replies
}

async fn block_provider(
    owner: &Worker<Application>,
) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
    let (entered, started) = oneshot::channel();
    let (release, wait) = oneshot::channel();
    owner
        .call(move |state| {
            let mut gate = Some((entered, wait));
            let monitor = state.monitor.clone();
            state
                .data
                .prediction
                .set_updater("ElecPriceImport", move |_| {
                    if let Some((entered, wait)) = gate.take() {
                        let _ = entered.send(());
                        let _ = wait.blocking_recv();
                    }
                    if monitor.cancelled() {
                        return Err(eos_data::DataError::runtime("request refused"));
                    }
                    Ok(())
                })
                .unwrap();
        })
        .await
        .unwrap();
    (started, release)
}

async fn start(
    world: &support::World,
    pins: Pins,
) -> (Worker<Application>, Arc<App>, watch::Receiver<Settings>) {
    start_with_clock(world, Some(pins)).await
}

async fn start_with_clock(
    world: &support::World,
    pins: Option<Pins>,
) -> (Worker<Application>, Arc<App>, watch::Receiver<Settings>) {
    start_with(world, pins, &[]).await
}

async fn start_with(
    world: &support::World,
    pins: Option<Pins>,
    environ: &[(&str, &str)],
) -> (Worker<Application>, Arc<App>, watch::Receiver<Settings>) {
    let folder = world.text.as_str();
    let folders = [("EOS_DIR", folder), ("EOS_CONFIG_DIR", folder)];
    let environ = folders.iter().chain(environ);
    let inputs = world.inputs(
        environ.map(|&(k, v)| (k.into(), v.into())).collect(),
        Dict::new(),
    );
    let (publish, settings) = watch::channel(Settings::initial());
    let offline = pins.is_some();
    let owner = Worker::start_inner(
        move || {
            let context = pins.as_ref().map(Pins::context).unwrap_or_default();
            let log = Arc::new(Logger::new(None));
            eos_log::attach(log.clone());
            eos_time::context::with_context(context, || {
                Application::open(inputs, pins, log, publish, watch::channel(None).0)
            })
        },
        offline,
    )
    .await
    .unwrap();
    let redirects = settings.clone();
    let source: SettingsSource = Arc::new(move || redirects.borrow().server.clone());
    let app = Arc::new(
        owner
            .app(Arc::new(MemoryLog::default()), &source, None)
            .unwrap(),
    );
    (owner, app, settings)
}

async fn configure(app: &App, exchanges: &[Json]) -> Response {
    // Keep the recorded provider inputs but plan only one battery for an hour.
    let mut setup: Json = serde_json::from_slice(&recorded(&exchanges[0]).body).unwrap();
    setup["devices"] = serde_json::json!({
        "batteries": {"bat1": setup["devices"]["batteries"]["bat1"]},
        "inverters": {"inv1": setup["devices"]["inverters"]["inv1"]},
    });
    setup["optimization"]["horizon_hours"] = 1.into();
    setup["ems"] =
        serde_json::json!({"mode":"OPTIMIZATION","notify_url":"https://example.invalid/ready"});
    setup["pvforecast"]["homeassistant"] = serde_json::json!({"token":"test-only"});
    let config = app
        .handle(request("PUT", "/v1/config", &setup.to_string()))
        .await;
    assert_eq!(config.status, 200);
    assert_eq!(json(&config)["pvforecast"]["homeassistant"]["token"], "***");
    for exchange in exchanges.iter().skip(1).take_while(|x| x["label"] != "run") {
        assert_eq!(
            app.handle(recorded(exchange)).await.status,
            exchange["response"]["status"]
        );
    }
    config
}

async fn notified_plans(owner: &Worker<Application>) -> tokio::sync::mpsc::Receiver<Response> {
    let (observed, notifications) = tokio::sync::mpsc::channel(2);
    owner
        .call(move |state| {
            let (_, plan) = state
                .probes()
                .into_iter()
                .find(|(name, _)| *name == "fastapi_energy_management_plan_get")
                .unwrap();
            state.connections.notifications =
                Notifications::with_sender(state.log.clone(), state.monitor.clone(), move |_| {
                    let at_send =
                        render_reply(plan().unwrap(), &ResponseModel::None, "plan").unwrap();
                    observed.try_send(at_send).is_ok()
                })
                .unwrap();
        })
        .await
        .unwrap();

    notifications
}

#[tokio::test(flavor = "current_thread")]
async fn reads_during_scheduled_planning_and_forecast_update() {
    let trace: Json = serde_json::from_str(include_str!(
        "../../../../../parity/rest/golden/e/configured.json"
    ))
    .unwrap();
    let exchanges = trace["exchanges"].as_array().unwrap();
    let world = support::World::new("publication");
    let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
    let (owner, app, settings) = start(&world, pins.clone()).await;
    configure(&app, exchanges).await;
    // The pinned transport rejects Node-RED requests. Delivery fails after
    // commitment, so the new plan and its failed delivery must appear together.
    let config = app
        .handle(request(
            "PUT",
            CONFIG,
            r#"{"adapter":{"provider":["NodeRED"]}}"#,
        ))
        .await;
    assert_eq!(config.status, 200);
    let initial = check_routes(&owner, &app, 404).await;
    assert_eq!(initial[CONFIG], config);
    let mut notifications = notified_plans(&owner).await;
    let (started, release) = block_provider(&owner).await;
    let life = lifecycle::lifespan(&owner, settings, Arc::new(Logger::new(None)));
    let JobFn::Async(schedule) = &life.jobs[6] else {
        panic!("expected scheduled EMS job")
    };
    let run = tokio::spawn(schedule());
    tokio::time::timeout(Duration::from_secs(3), started)
        .await
        .unwrap()
        .unwrap();
    let runtime = json(&read(&app, "/v1/runtime").await);
    assert_eq!(runtime["running"], "scheduled");
    assert!(runtime["dispatch_errors"].is_null());
    assert_eq!(runtime["stage"], "FORECAST_RETRIEVAL");
    assert!(runtime["last_run_at"].is_null());
    let mut save = request("POST", "/v1/admin/database/save", "");
    save.headers
        .push((b"idempotency-key".to_vec(), b"retry-0001".to_vec()));
    let accepted = app.clone();
    let queued = save.clone();
    let write = tokio::spawn(async move { accepted.handle(queued).await });
    tokio::task::yield_now().await;
    assert_eq!(
        json(&read(&app, "/v1/operations/retry-0001").await)["state"],
        "queued"
    );
    assert_eq!(app.handle(save).await.status, 409);
    for (path, expected) in &initial {
        assert_eq!(&read(&app, path).await, expected, "{path}");
    }
    release.send(()).unwrap();
    run.await.unwrap().unwrap();
    assert_eq!(write.await.unwrap().status, 200);
    assert_eq!(
        json(&read(&app, "/v1/operations/retry-0001").await)["state"],
        "completed"
    );
    let updated = json(&read(&app, "/v1/runtime").await);
    assert_eq!(updated["stage"], "IDLE");
    assert_eq!(updated["dispatch_errors"], 1);
    assert!(updated["last_dispatch_at"].is_null());
    assert!(updated["last_run_at"].is_string());
    assert_eq!(
        updated["last_run_at"],
        json(&read(&app, "/v1/health").await)["energy-management"]["last_run_datetime"]
    );
    assert!(updated["revision"].as_u64() > runtime["revision"].as_u64());
    assert!(updated["last_save_at"].is_string());
    let first = check_routes(&owner, &app, 200).await;
    assert_ne!(
        first[CONFIG], initial[CONFIG],
        "computed optimization keys changed"
    );
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), notifications.recv())
            .await
            .unwrap()
            .unwrap(),
        first[PLAN]
    );

    pins.set_clock(pins.now_us() + 1_000_000);
    let (started, release) = block_provider(&owner).await;
    let updating = app.clone();
    let update = tokio::spawn(async move {
        updating
            .handle(request("POST", "/v1/prediction/update", ""))
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), started)
        .await
        .unwrap()
        .unwrap();
    // A disconnected write still runs. A subsequent live key read observes
    // the write in FIFO order. Published GETs must see the previous state.
    let mut key = std::pin::pin!(app.handle(request("GET", "/v1/config/ems/interval", "")));
    {
        let mut write =
            std::pin::pin!(app.handle(request("PUT", "/v1/config/ems/interval", "600")));
        std::future::poll_fn(|cx| {
            assert!(write.as_mut().poll(cx).is_pending());
            assert!(key.as_mut().poll(cx).is_pending());
            std::task::Poll::Ready(())
        })
        .await;
    }
    for (path, expected) in &first {
        assert_eq!(&read(&app, path).await, expected, "{path}");
    }
    release.send(()).unwrap();
    assert_eq!(update.await.unwrap().status, 200);
    assert_eq!(json(&key.await), 600.0);
    assert_eq!(
        json(&read(&app, "/v1/config").await)["ems"]["interval"],
        600.0
    );
    assert_eq!(read(&app, PLAN).await, first[PLAN]);

    let after_settings = json(&read(&app, "/v1/runtime").await);
    assert_eq!(after_settings["last_run_at"], updated["last_run_at"]);
    // Replacing a plan under the same frozen clock must still republish it.
    pins.set_clock(pins.now_us() - 1_000_000);
    let second = app
        .handle(request(
            "POST",
            "/v1/energy-management/run",
            r#"{"soc":{"bat1":35.0}}"#,
        ))
        .await;
    assert_eq!(second.status, 200);
    assert_ne!(second, first[PLAN]);
    assert_eq!(read(&app, PLAN).await, second);
    let replaced = json(&read(&app, "/v1/runtime").await);
    assert_eq!(
        replaced["revision"].as_u64().unwrap(),
        after_settings["revision"].as_u64().unwrap() + 1
    );
    let before_failure = check_routes(&owner, &app, 200).await;
    let failed = exchanges
        .iter()
        .find(|x| x["label"] == "run with an unknown changed device")
        .unwrap();
    assert_eq!(app.handle(recorded(failed)).await.status, 422);
    assert_eq!(check_routes(&owner, &app, 200).await, before_failure);
    let unchanged = json(&read(&app, "/v1/runtime").await);
    assert_eq!(unchanged["revision"], replaced["revision"]);
    assert_eq!(unchanged["last_run_at"], replaced["last_run_at"]);
}

#[tokio::test(flavor = "current_thread")]
async fn planning_workload_counts_elapsed_slots_and_leaves_the_plan_untouched() {
    let world = support::World::new("planning-workload");
    // At 12:07 Berlin time on the spring transition, eleven hours have elapsed.
    let (_, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-29T10:07:00Z").unwrap()),
    )
    .await;
    let path = "/v1/energy-management/workload";
    let config = serde_json::json!({
        "general":{"timezone_override":"Europe/Berlin"},
        "optimization":{"horizon_hours":24, "interval_sec":900, "tail_horizon_hours":12},
        "prediction":{"hours":48},
    });
    let put = app
        .handle(request("PUT", CONFIG, &config.to_string()))
        .await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let plan = read(&app, PLAN).await;
    let preview = read(&app, path).await;
    assert_eq!(preview.status, 200);
    assert_eq!(
        preview.header("cache-control"),
        Some(b"no-store".as_slice())
    );
    let body = json(&preview);
    assert_eq!(body["control_slots"], 96);
    assert_eq!(body["forecast_slots"], 236);
    assert_eq!(body["tail_slots"], 48);
    assert_eq!(body["cycle_slots"], 0);
    assert_eq!(body["errors"], serde_json::json!([]));
    // Deriving the site zone from coordinates must use the same local midnight.
    let site = serde_json::json!({"general":{
        "timezone_override":null, "latitude":52.52, "longitude":13.405
    }});
    let put = app.handle(request("PUT", CONFIG, &site.to_string())).await;
    assert_eq!(put.status, 200, "{}", json(&put));
    assert_eq!(json(&read(&app, path).await), body);
    for (hours, key) in [(300, "warnings"), (9600, "errors")] {
        let patch = serde_json::json!({"prediction":{"hours":hours}});
        let put = app.handle(request("PUT", CONFIG, &patch.to_string())).await;
        assert_eq!(put.status, 200, "{}", json(&put));
        let report = json(&read(&app, path).await);
        assert!(!report[key].as_array().unwrap().is_empty(), "{report}");
    }
    assert_eq!(read(&app, PLAN).await, plan);
}

#[tokio::test(flavor = "current_thread")]
async fn manual_weather_refresh_reports_exhausted_sources_and_recovers_on_reconfigure() {
    let world = support::World::new("weather-failure");
    let (_, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-26T12:00:00Z").unwrap()),
    )
    .await;
    let config = serde_json::json!({
        "general":{"latitude":50., "longitude":10.},
        "weather":{"provider":"OpenMeteo"},
        "prediction":{"hours":4, "weather_fallback_providers":["BrightSky"], "weather_max_age_hours":3}
    });
    let put = app
        .handle(request("PUT", CONFIG, &config.to_string()))
        .await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let before = json(&read(&app, "/v1/models").await);
    assert_eq!(before["weather"]["state"], "waiting");
    // The pinned service has no weather fixtures or network transport.
    for path in ["/v1/prediction/update", "/v1/prediction/update/OpenMeteo"] {
        let result = app.handle(request("POST", path, "")).await;
        assert_eq!(result.status, 503);
        assert_eq!(json(&result)["title"], "Prediction update failed");
    }
    // Another provider alone does not report the weather.
    let other = "/v1/prediction/update/LoadImport?force_enable=true";
    assert_eq!(app.handle(request("POST", other, "")).await.status, 200);
    let failed = json(&read(&app, "/v1/models").await);
    assert_eq!(failed["weather"]["state"], "error");
    assert!(failed["weather"]["reason"].is_string());
    assert!(failed["weather"]["last_success_at"].is_null());
    assert!(failed["weather"]["active_provider"].is_null());
    let invalid = app
        .handle(request("POST", "/v1/prediction/update/Unknown", ""))
        .await;
    assert_eq!(invalid.status, 404);
    let put = app
        .handle(request(
            "PUT",
            CONFIG,
            r#"{"weather":{"provider":"WeatherImport"}}"#,
        ))
        .await;
    assert_eq!(put.status, 200);
    assert_eq!(
        json(&read(&app, "/v1/models").await)["weather"]["state"],
        "import"
    );
    assert_eq!(
        app.handle(request("POST", "/v1/prediction/update", ""))
            .await
            .status,
        200
    );
}

#[tokio::test(flavor = "current_thread")]
async fn models_contract_rejects_unscoped_or_unconfirmed_actions() {
    let world = support::World::new("models-contract");
    let (_, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-26T12:00:00Z").unwrap()),
    )
    .await;
    let get = read(&app, "/v1/models").await;
    assert_eq!(get.status, 200);
    assert_eq!(get.header("cache-control"), Some(b"no-store".as_slice()));
    let initial = json(&get);
    assert_eq!(initial["price_forecast"]["lookback_days"], 35);
    assert_eq!(initial["price_forecast"]["uses_price_history"], false);
    let status = json(&read(&app, "/v1/runtime").await);
    let providers = status["provider_capabilities"].as_array().unwrap();
    assert_eq!(providers.len(), 34);
    assert_eq!(providers.iter().filter(|p| p["import"] == true).count(), 6);
    for p in providers {
        let id = p["id"].as_str().unwrap();
        assert_eq!(p["import"], id.ends_with("Import"));
        assert_eq!(p["enabled"], false);
    }
    assert!(
        providers
            .iter()
            .any(|p| p["id"] == "FeedInTariffTibber" && p["price_history"] == true)
    );
    assert_eq!(
        initial["price_forecast"]["benchmark"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    let rows = initial["models"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for (row, id) in rows
        .iter()
        .zip(["adaptive-pv", "residual-load", "presence", "thermal"])
    {
        assert_eq!(row["id"], id);
        assert_eq!(row["state"], "disabled");
        assert!(row["reason"].is_string());
        assert_eq!(row["actions"], serde_json::json!([]));
        assert_eq!(row["metrics"], serde_json::json!([]));
        assert_eq!(row["coverage"], serde_json::json!([]));
        for key in ["fallback", "last_trained_at", "progress"] {
            assert_eq!(row.get(key), Some(&Json::Null));
        }
    }
    for (suffix, body, status) in [
        ("other/retrain", "{}", 404),
        ("other/retrain", "invalid", 404),
        ("presence/delete", "{}", 404),
        ("thermal/retrain", "{}", 409),
        ("presence/retrain", "{\"confirm\":true}", 422),
        ("adaptive-pv/reset", "", 422),
        ("adaptive-pv/reset", "{}", 422),
        ("adaptive-pv/reset", "[true]", 422),
        ("adaptive-pv/reset", "{\"confirm\":false}", 422),
        ("adaptive-pv/reset", "{\"confirm\":\"true\"}", 422),
        (
            "adaptive-pv/reset",
            "{\"confirm\":false,\"confirm\":true}",
            422,
        ),
        ("adaptive-pv/reset", "{\"confirm\":true,\"all\":true}", 422),
        ("adaptive-pv/reset", "{\"confirm\":true}", 409),
    ] {
        let path = format!("/v1/models/{suffix}");
        let result = app.handle(request("POST", &path, body)).await;
        assert_eq!(result.status, status, "{path} {body}");
        assert_eq!(
            result.header("content-type"),
            Some(b"application/problem+json".as_slice())
        );
        assert_eq!(json(&result)["instance"], path);
    }
    let mut wrong_type = request(
        "POST",
        "/v1/models/residual-load/reset",
        "{\"confirm\":true}",
    );
    wrong_type.headers.clear();
    assert_eq!(app.handle(wrong_type).await.status, 415);
    assert_eq!(json(&read(&app, "/v1/models").await), initial);
    for (days, keep) in [(180, true), (35, false)] {
        let patch = serde_json::json!({"prediction": {"price_lookback_days": days, "keep_price_history": keep}});
        let response = app.handle(request("PUT", CONFIG, &patch.to_string())).await;
        assert_eq!(response.status, 200);
        let status = json(&read(&app, "/v1/models").await);
        assert_eq!(status["price_forecast"]["lookback_days"], days);
        assert_eq!(status["price_forecast"]["keep_history"], keep);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn models_presence_refit_uses_only_local_history_and_never_runs_ems() {
    let world = support::World::new("models-presence");
    let (owner, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-26T12:00:00Z").unwrap()),
    )
    .await;
    let config = serde_json::json!({
        "general":{"latitude":50., "longitude":10.},
        "prediction":{"hours":1, "price_lookback_days":56,"keep_price_history":true},
        "measurement":{"channels":{"motion":{"quantity":"presence","unit":"1"},"micro":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":600}}},
        "presence":{"provider":"PresenceHistory","sample_max_age_seconds":3600,"zones":{"hall":{"measurement_key":"motion"}}},
        "thermal":{"zones":{"hall":{"zone_id":"hall","enabled":true,"model_reference":"building",
            "room_temperature_measurement_key":"hall_temperature",
            "comfort":{"min_temperature_c":18.,"target_temperature_c":20.,"max_temperature_c":22.}}}},
        "elecprice":{"provider":"ElecPriceResidualLoad"},
        "pvforecast":{"provider":"PVForecastAdaptiveAkkudoktor","planes":[{"peakpower":5.0,"measurement_key":"micro"}]}
    });
    let put = app
        .handle(request("PUT", CONFIG, &config.to_string()))
        .await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let before = json(&read(&app, "/v1/models").await);
    assert_eq!(before["price_forecast"]["lookback_days"], 56);
    assert_eq!(before["price_forecast"]["keep_history"], true);
    let rows = &before["models"];
    assert_eq!(rows[0]["state"], "learning", "{before}");
    assert_eq!(rows[0]["accuracy_history"], serde_json::json!([]));
    let allocated = rows[0]["coverage"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["label"] == "Archive allocation")
        .unwrap();
    assert_eq!(allocated["unit"], "MiB");
    assert!(allocated["value"].as_f64().unwrap() > 0.);
    assert!(rows[1].get("accuracy_history").is_none());
    assert_eq!(rows[1]["state"], "unavailable");
    assert_eq!(rows[2]["actions"], serde_json::json!(["retrain"]));
    assert_eq!(rows[2]["progress"], Json::Null);
    assert_eq!(rows[3]["state"], "unavailable");
    assert_eq!(rows[3]["actions"], serde_json::json!([]));
    assert_eq!(rows[3]["coverage"][0]["value"], 1);
    let result = app
        .handle(request("POST", "/v1/models/presence/retrain", "{}"))
        .await;
    assert_eq!(result.status, 200, "{}", json(&result));
    let after = json(&result);
    for i in [0, 1, 3] {
        assert_eq!(rows[i], after["models"][i]);
    }
    let presence = &after["models"][2];
    assert_eq!(presence["state"], "learning");
    assert_eq!(presence["progress"]["completed"], 0.);
    assert_eq!(presence["progress"]["total"], 7.);
    assert_eq!(
        presence["diagnostics"]["missing_areas"],
        serde_json::json!(["hall"])
    );
    assert_eq!(presence["last_trained_at"], Json::Null);
    assert_eq!(json(&read(&app, "/v1/models").await), after);
    let now = instant_us("2026-03-26T12:00:00Z").unwrap() / 1_000_000;
    let readings = (1..=192)
        .map(
            |hour| serde_json::json!({"key":"motion","date_time":now - hour*3600,"value":hour % 2}),
        )
        .collect::<Vec<_>>();
    let put = app
        .handle(request(
            "PUT",
            "/v1/measurement/samples",
            &Json::Array(readings).to_string(),
        ))
        .await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let result = app
        .handle(request("POST", "/v1/models/presence/retrain", "{}"))
        .await;
    assert_eq!(result.status, 200, "{}", json(&result));
    let trained = &json(&result)["models"][2];
    assert_eq!(trained["state"], "ready", "{trained}");
    assert_eq!(
        trained["diagnostics"]["missing_areas"],
        serde_json::json!([])
    );
    assert_eq!(trained["coverage"][1]["value"], 8.);
    assert_eq!(trained["progress"]["completed"], 7.);
    assert!(trained["last_trained_at"].is_string());
    assert!(
        owner
            .call(|s| s.ems.last_run_datetime().is_none())
            .await
            .unwrap()
    );
    assert_eq!(read(&app, PLAN).await.status, 404);
    assert_eq!(
        app.handle(request(
            "POST",
            "/v1/models/presence/reset",
            "{\"confirm\":true}"
        ))
        .await
        .status,
        409
    );
}

#[tokio::test(flavor = "current_thread")]
async fn models_price_reset_requires_confirmation_even_when_available() {
    use eos_residualload::{
        cal::{Day, HOUR},
        core::{Inputs, StageA, WEATHER_LEADS, WEATHER_WIDTH, local_midnight_utc},
        frame::Frame,
    };
    let world = support::World::new("models-reset");
    let (owner, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-26T12:00:00Z").unwrap()),
    )
    .await;
    let config = r#"{"elecprice":{"provider":"ElecPriceResidualLoad"}}"#;
    let put = app.handle(request("PUT", CONFIG, config)).await;
    assert_eq!(put.status, 200);
    owner
        .call(|s| {
            let engine = s.price_models.engine(&s.config).unwrap();
            let month = Day::parse("2026-03-01").unwrap();
            let start = local_midnight_utc(month.plus_days(-80));
            let index: Vec<_> = (0..1600).map(|i| start + i * HOUR).collect();
            let mut meas = Frame::new(index.clone(), vec![vec![f64::NAN; index.len()]; 4]);
            meas.columns[0].fill(100.);
            let weather = WEATHER_LEADS
                .into_iter()
                .map(|lead| {
                    (
                        lead,
                        Frame::new(index.clone(), vec![vec![10.; index.len()]; WEATHER_WIDTH]),
                    )
                })
                .collect();
            let mut stage = StageA::default();
            stage
                .train_month(
                    &Inputs {
                        meas,
                        weather,
                        ..Default::default()
                    },
                    month,
                )
                .unwrap();
            engine.cache.save_month(&stage, month).unwrap();
        })
        .await
        .unwrap();
    let get = json(&read(&app, "/v1/models").await);
    assert_eq!(get["models"][1]["progress"]["completed"], 4.);
    assert_eq!(get["models"][1]["actions"], serde_json::json!(["reset"]));
    let path = "/v1/models/residual-load/reset";
    let missing = app.handle(request("POST", path, "{}")).await;
    assert_eq!(missing.status, 422);
    assert_eq!(json(&read(&app, "/v1/models").await), get);
    let reset = app
        .handle(request("POST", path, r#"{"confirm":true}"#))
        .await;
    assert_eq!(reset.status, 200, "{}", json(&reset));
    let after = json(&reset);
    assert_eq!(after["models"][1]["progress"]["completed"], 0.);
    assert_eq!(after["models"][1]["actions"], serde_json::json!([]));
    assert_eq!(json(&read(&app, "/v1/models").await), after);
    for i in [0, 2, 3] {
        assert_eq!(after["models"][i], get["models"][i]);
    }
    assert!(
        owner
            .call(|s| s.ems.last_run_datetime().is_none())
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn numeric_transfer_checks_destination_before_importing() {
    let world = support::World::new("frame-transfer");
    let (_owner, app, _) = start(
        &world,
        Pins::new(instant_us("2026-03-26T12:00:00Z").unwrap()),
    )
    .await;
    let settings = r#"{"measurement":{"channels":{"probe":{"quantity":"temperature","unit":"degC"}}},"weather":{"provider":"WeatherImport"}}"#;
    let put = app.handle(request("PUT", CONFIG, settings)).await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let runtime = json(&read(&app, "/v1/runtime").await);
    assert!(
        runtime["provider_capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["id"] == "WeatherImport" && entry["enabled"] == true)
    );
    for (dst, src, key) in [
        ("/v1/measurement/dataframe", "measurement", "probe"),
        (
            "/v1/prediction/import/WeatherImport",
            "prediction",
            "weather_temp_air",
        ),
    ] {
        let body = serde_json::json!({"tz":"UTC","dtypes":{(key):"float64"},"data":{
            "2026-03-26T10:00:00.000Z":{(key):1.0},
            "2026-03-26T11:00:00.000Z":{(key):7.5},
            "2026-03-26T12:00:00.000Z":{(key):2.0}
        }});
        for (name, status) in [("bad_column", 422), (key, 200)] {
            let mut input = request("PUT", dst, &body.to_string());
            input
                .headers
                .push((b"x-wattwerk-column".to_vec(), name.as_bytes().to_vec()));
            let response = app.handle(input).await;
            assert_eq!(
                response.status,
                status,
                "{}",
                String::from_utf8_lossy(&response.body)
            );
        }
        let url = format!(
            "/v1/{src}/series?key={key}&processing=raw&start_datetime=2026-03-26T10:00:00Z&end_datetime=2026-03-26T13:00:00Z"
        );
        let value = json(&read(&app, &url).await);
        assert!(
            value["data"]
                .as_object()
                .is_some_and(|d| d.values().any(|v| v == 7.5)),
            "{value}"
        );
        let mut deletion = request(
            "DELETE",
            &format!(
                "/v1/{src}/range?key={key}&start_datetime=2026-03-26T11:00:00Z&end_datetime=2026-03-26T12:00:00Z"
            ),
            "",
        );
        // The same handlers and sequences with a small projection budget.
        deletion.range_response_limit = Some(1);
        let refused = app.handle(deletion.clone()).await;
        assert_eq!(refused.status, 413, "{src}: {}", json(&refused));
        assert_eq!(json(&read(&app, &url).await), value, "{src}");
        deletion
            .headers
            .push((b"prefer".to_vec(), b"return=minimal".to_vec()));
        let receipt = app.handle(deletion).await;
        assert_eq!(json(&receipt), serde_json::json!({"deleted":true}), "{src}");
        let remaining = json(&read(&app, &url).await);
        let data = remaining["data"].as_object().unwrap();
        assert_eq!(data.len(), 2, "{src}: {remaining}");
        assert!(
            data.values().any(|v| v == 1.0) && data.values().any(|v| v == 2.0),
            "{src}: {remaining}"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn observed_heat_is_compared_without_adopting_the_fit() {
    let world = support::World::new("observed-heat");
    let now = instant_us("2026-03-26T12:00:00Z").unwrap();
    let (_owner, app, _) = start(&world, Pins::new(now)).await;
    let settings = r#"{
        "devices":{"heat_sources":{"hp":{"device_id":"hp","enabled":true,"kind":"heat_pump","zone_ids":["living"],
            "heat_pump":{"preset":"aira_6","delivery_temperature_c":35},
            "max_electric_power_w":3000,"electric_power_measurement_key":"power","thermal_power_measurement_key":"heat"}}},
        "thermal":{"zones":{"living":{"zone_id":"living","enabled":true,"model_reference":"building",
            "model_parameters":{"room_loss_per_hour":0.2,"room_mass_exchange_per_hour":0.6,"mass_capacity_ratio":4,"heat_gain_kelvin_per_kwh":1.8},
            "comfort":{"min_temperature_c":20,"target_temperature_c":21,"max_temperature_c":23},
            "room_temperature_measurement_key":"room","outdoor_temperature_measurement_key":"outside"}}},
        "measurement":{"channels":{"room":{"quantity":"temperature","unit":"degC"},"outside":{"quantity":"temperature","unit":"degC"},
            "power":{"quantity":"power","unit":"W","integration_method":"hold","max_gap_seconds":600},
            "heat":{"quantity":"power","unit":"kW","integration_method":"hold","max_gap_seconds":600}}}
    }"#;
    let put = app.handle(request("PUT", CONFIG, settings)).await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let before = json(&read(&app, CONFIG).await);
    let path = "/v1/thermal/identification/living";
    let empty = json(&read(&app, path).await);
    assert_eq!(empty["state"], "insufficient", "{empty}");
    let mut samples = Vec::new();
    let (mut air, mut mass) = (20., 20.);
    for i in 0..=576 {
        let outside = 6. + 3. * (f64::from(i) / 46.).sin();
        let heat = if i % 42 < 19 { 2.1 } else { 0. };
        for (key, value) in [("room", air), ("outside", outside), ("heat", heat)] {
            samples.push(serde_json::json!({"key":key,"date_time":now/1_000_000-i64::from(576-i)*300,"value":value}));
        }
        for _ in 0..60 {
            let flux = 0.6 * (air - mass);
            air += (0.12 * (outside - air) - flux + 1.8 * heat) / 720.;
            mass += flux / (4. * 720.);
        }
    }
    let put = app
        .handle(request(
            "PUT",
            "/v1/measurement/samples",
            &Json::Array(samples).to_string(),
        ))
        .await;
    assert_eq!(put.status, 200, "{}", json(&put));
    let result = json(&read(&app, path).await);
    assert_eq!(result["state"], "observed", "{result}");
    assert!(result["candidate"].as_f64().unwrap() < 0.05);
    for baseline in ["persistence", "configured"] {
        assert!(result[baseline].as_f64().unwrap() > result["candidate"].as_f64().unwrap());
    }
    // An abrupt temperature shift in the held-out third must not hide the
    // comparison or expose rejected parameters as an accepted model.
    let shifted = (420..=576)
        .map(|i| {
            serde_json::json!({
                "key":"room","date_time":now/1_000_000-i64::from(576-i)*300,
                "value":if i / 6 % 2 == 0 { 14.0 } else { 26.0 }
            })
        })
        .collect();
    let put = app
        .handle(request(
            "PUT",
            "/v1/measurement/samples",
            &Json::Array(shifted).to_string(),
        ))
        .await;
    assert_eq!(put.status, 200);
    let rejected = json(&read(&app, path).await);
    assert_eq!(rejected["state"], "insufficient", "{rejected}");
    assert!(rejected["candidate"].as_f64().unwrap() > 0.75);
    assert!(rejected["configured"].is_number() && rejected["persistence"].is_number());
    assert!(rejected.get("parameters").is_none());
    assert_eq!(json(&read(&app, CONFIG).await), before);
    assert_eq!(read(&app, PLAN).await.status, 404);
}

#[tokio::test(flavor = "current_thread")]
async fn restart_saves_automatic_settings_only() {
    for mode in ["AUTOMATIC", "MANUAL", "untouched", "refused"] {
        let world = support::World::new(mode);
        let (owner, app, settings) = start_with_clock(&world, None).await;
        let file = world.root.join("EOS.config.json");
        let before = std::fs::read(&file).ok();
        let saved = async || json(&read(&app, "/v1/runtime").await)["settings_saved"].clone();
        assert_eq!(saved().await, true);
        if mode == "refused" {
            // The remaining state is saved nevertheless.
            std::fs::remove_file(&file).unwrap();
            std::fs::create_dir(&file).unwrap();
            std::fs::create_dir(world.root.join("measurement.json")).unwrap();
        } else if mode != "untouched" {
            let body =
                serde_json::json!({"general":{"config_save_mode":mode},"ems":{"interval":607}});
            let put = app.handle(request("PUT", CONFIG, &body.to_string())).await;
            assert_eq!(put.status, 200, "{}", json(&put));
            assert_eq!(saved().await, false);
        }
        // A restart saves before it answers.
        let _life = lifecycle::lifespan(&owner, settings, Arc::new(Logger::new(None)));
        assert_eq!(app.handle(request("POST", RESTART, "")).await.status, 200);
        let after = std::fs::read(&file).ok();
        let failed = &json(&read(&app, "/v1/runtime").await)["save_failed"];
        assert_eq!(*failed, mode == "refused");
        assert!(world.root.join("cache/cachefilestore.json").is_file());
        if mode == "refused" {
            continue;
        }
        assert_eq!(saved().await, mode != "MANUAL");
        if mode == "MANUAL" {
            assert_eq!(after, before);
            continue;
        }
        // The settings in use also replace the untouched minimum file of a first start.
        let saved: Json = serde_json::from_slice(&after.unwrap()).unwrap();
        assert_eq!(saved["cache"]["subpath"], "cache");
        assert_eq!(
            saved["ems"]["interval"],
            if mode == "AUTOMATIC" {
                607.0.into()
            } else {
                Json::Null
            }
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_settings_of_a_file_that_was_loaded_count_as_saved() {
    let old = r#"{"general": {"version": "0.2.0"}, "ems": {"interval": 607}}"#;
    for (text, interval, loaded) in [(old, 607.0, true), ("{", 300.0, false)] {
        let world = support::World::new("loaded");
        let file = world.root.join("EOS.config.json");
        std::fs::write(&file, text).unwrap();
        let (_owner, app, _) = start_with_clock(&world, None).await;
        assert_eq!(json(&read(&app, CONFIG).await)["ems"]["interval"], interval);
        let runtime = json(&read(&app, "/v1/runtime").await);
        assert_eq!(runtime["settings_saved"], loaded);
        assert_eq!(runtime["settings_pending"], false);
        // A file that could not be loaded is not saved automatically before that.
        assert_eq!(runtime["settings_autosave"], loaded);
        // The former version is migrated in its file, a broken file stays.
        assert_eq!(std::fs::read_to_string(&file).unwrap() == text, !loaded);
        // Only an explicit save replaces the broken file.
        let save = app.handle(request("PUT", "/v1/config/file", "")).await;
        assert_eq!(save.status, 200);
        // The file cannot hold a null in place of a default.
        // It leaves out empty values, which mostly are the same as missing ones.
        for (setting, value, saved, autosave) in [
            ("devices/batteries", "{}", true, true),
            ("pvforecast/planes", "[]", true, true),
            ("adapter/provider", "[]", true, true),
            ("adapter/mqtt/device_ids", "[]", false, false),
            ("adapter/mqtt/device_ids", "null", true, true),
            ("general/latitude", "null", false, false),
            ("general/latitude", "52.52", true, true),
            ("optimization/penalties", "{}", false, false),
        ] {
            let put = request("PUT", &format!("/v1/config/{setting}"), value);
            assert_eq!(app.handle(put).await.status, 200);
            let save = app.handle(request("PUT", "/v1/config/file", "")).await;
            assert_eq!(save.status, 200);
            let runtime = json(&read(&app, "/v1/runtime").await);
            assert_eq!(runtime["settings_saved"], saved, "{setting}");
            assert_eq!(runtime["settings_autosave"], autosave, "{setting}");
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_write_can_ask_for_the_settings_its_client_has_seen() {
    let world = support::World::new("seen");
    let (_owner, app, _) = start_with_clock(&world, None).await;
    let file = world.root.join("EOS.config.json");
    let tag = |response: &Response| {
        let mut headers = response.headers.iter();
        let found = headers.find(|(name, _)| name == "x-wattwerk-settings");
        found.expect("no tag of the settings").1.clone()
    };
    let write = async |method, target, body, seen: &[u8]| {
        let mut write = request(method, target, body);
        let header = (b"x-wattwerk-settings".to_vec(), seen.to_vec());
        write.headers.push(header);
        app.handle(write).await
    };
    let (interval, token) = ("/v1/config/ems/interval", "/v1/config/load/vrm/token");
    let first = tag(&read(&app, CONFIG).await);
    let own = write("PUT", interval, "607", &first).await;
    assert_eq!(own.status, 200, "{}", json(&own));
    let seen = tag(&own);
    assert_ne!(seen, first);
    assert_eq!(tag(&read(&app, CONFIG).await), seen);
    // Another client changes a setting, or a secret that every answer hides.
    for (target, theirs, back) in [
        ("/v1/config/general/latitude", "47.0", None),
        (token, r#""first""#, None),
        (token, r#""second""#, Some(r#""first""#)),
    ] {
        let seen = tag(&read(&app, CONFIG).await);
        let other = app.handle(request("PUT", target, theirs)).await;
        assert_eq!(other.status, 200, "{}", json(&other));
        let before = std::fs::read(&file).ok();
        for (method, target, body) in [
            ("PUT", "/v1/config/file", ""),
            ("PUT", interval, "608"),
            ("PUT", CONFIG, r#"{"ems": {"interval": 608}}"#),
            ("POST", "/v1/config/reset", ""),
        ] {
            let refused = write(method, target, body, &seen).await;
            assert_eq!(refused.status, 412, "{target}");
            assert_eq!(json(&refused)["title"], "Settings changed meanwhile");
        }
        assert_eq!(std::fs::read(&file).ok(), before);
        let now = read(&app, CONFIG).await;
        assert_eq!(json(&now)["ems"]["interval"], 607.0);
        assert_ne!(tag(&now), seen);
        if let Some(back) = back {
            // The same settings again are the ones the client has seen.
            assert_eq!(app.handle(request("PUT", target, back)).await.status, 200);
            assert_eq!(write("PUT", "/v1/config/file", "", &seen).await.status, 200);
        }
    }
    let runtime = async || json(&read(&app, "/v1/runtime").await);
    assert_eq!(runtime().await["settings_saved"], true);
    // No save is promised for a file that would be too large.
    let import = "/v1/config/load/loadimport/import_json";
    for (length, autosave) in [(1 << 10, true), (17 << 20, false)] {
        let text = serde_json::to_string(&"x".repeat(length)).unwrap();
        assert_eq!(app.handle(request("PUT", import, &text)).await.status, 200);
        let runtime = runtime().await;
        assert_eq!(runtime["settings_saved"], false);
        assert_eq!(runtime["settings_autosave"], autosave);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn an_edited_file_is_kept_and_reported() {
    let world = support::World::new("edited");
    let file = world.root.join("EOS.config.json");
    let document = |latitude: &str| {
        format!(
            r#"{{"general": {{"version": "{}", "latitude": {latitude}}}, "logging": {{"file_level": "INFO"}}}}"#,
            crate::startup::EOS_VERSION
        )
    };
    std::fs::write(&file, document("50.0")).unwrap();
    let (owner, app, settings) = start_with_clock(&world, None).await;
    let reports = |text: &str| {
        std::fs::read_to_string(world.root.join("output/eos.log"))
            .unwrap()
            .lines()
            .filter(|line| line.contains(text))
            .count()
    };
    // Files that cannot be loaded: the settings in use and the file stay. The log names the
    // mistake, but not a rejected value.
    for edited in ["{".to_owned(), document(r#""north-private""#)] {
        std::fs::write(&file, &edited).unwrap();
        let reset = app.handle(request("POST", "/v1/config/reset", "")).await;
        assert_eq!(reset.status, 400);
        assert_eq!(reports("Failed to read configuration file"), 1);
        assert_eq!(reports("line 1 column 2"), 1);
        let latitude = app
            .handle(request("GET", "/v1/config/general/latitude", ""))
            .await;
        assert_eq!(json(&latitude), 50.0);
    }
    let _life = lifecycle::lifespan(&owner, settings, Arc::new(Logger::new(None)));
    let restart = app.handle(request("POST", RESTART, "")).await;
    assert_eq!(restart.status, 200);
    assert_eq!(reports("was changed since EOS last read or saved it."), 1);
    assert_eq!(reports("north-private"), 0);
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("north-private")
    );
}

#[tokio::test(flavor = "current_thread")]
async fn provider_panic_finishes_the_receipt_and_clears_run_progress() {
    let trace: Json = serde_json::from_str(include_str!(
        "../../../../../parity/rest/golden/e/configured.json"
    ))
    .unwrap();
    for source in ["run-panic", "scheduled-panic"] {
        let world = support::World::new(source);
        let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
        let (owner, app, settings) = start(&world, pins).await;
        configure(&app, trace["exchanges"].as_array().unwrap()).await;
        let (entered, mut invoked) = oneshot::channel();
        let (retry, mut retried) = oneshot::channel();
        owner
            .call(move |state| {
                let mut entered = Some(entered);
                let mut retry = Some(retry);
                state
                    .data
                    .prediction
                    .set_updater("ElecPriceImport", move |_| {
                        if let Some(first) = entered.take() {
                            first.send(()).unwrap();
                            panic!("provider failed")
                        }
                        retry.take().unwrap().send(()).unwrap();
                        Ok(())
                    })
                    .unwrap();
            })
            .await
            .unwrap();
        if source == "run-panic" {
            let mut update = request("POST", "/v1/prediction/update", "");
            update
                .headers
                .push((b"idempotency-key".to_vec(), b"panic-001".to_vec()));
            assert_eq!(app.handle(update.clone()).await.status, 500);
            let receipt = json(&read(&app, "/v1/operations/panic-001").await);
            assert_eq!(receipt["state"], "failed");
            assert!(receipt["finished_at"].is_string());
            assert_eq!(app.handle(update).await.status, 409);
        } else {
            let life = lifecycle::lifespan(&owner, settings, Arc::new(Logger::new(None)));
            let JobFn::Async(schedule) = &life.jobs[6] else {
                panic!("expected scheduled EMS job")
            };
            assert!(schedule().await.is_err());
        }
        assert_eq!(invoked.try_recv(), Ok(()));
        let idle = json(&read(&app, "/v1/runtime").await);
        assert!(idle["running"].is_null());
        assert_eq!(idle["stage"], "IDLE");
        assert_eq!(read(&app, "/v1/config/ems/interval").await.status, 200);
        let update = request("POST", "/v1/prediction/update", "");
        assert_eq!(app.handle(update).await.status, 200);
        assert_eq!(retried.try_recv(), Ok(()));
    }
}

/// Takes the place of the sockets of the announcement.
struct Announced;

static CALLS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn called(name: &str, service: &eos_mdns::Service) -> std::io::Result<()> {
    let call = format!(
        "{name} {} {:?} {:?}",
        service.port, service.addresses, service.properties[3]
    );
    CALLS.lock().unwrap().push(call);
    Ok(())
}

impl eos_mdns::Network for Announced {
    fn open(_: &eos_mdns::Interfaces, _: eos_mdns::Versions) -> std::io::Result<Self> {
        Ok(Self)
    }

    async fn register(&mut self, service: &mut eos_mdns::Service) -> std::io::Result<()> {
        called("register", service)
    }

    async fn set_interfaces(
        &mut self,
        _: &eos_mdns::Interfaces,
        _: eos_mdns::Versions,
    ) -> std::io::Result<()> {
        Ok(())
    }

    async fn update(&mut self, service: &eos_mdns::Service) -> std::io::Result<()> {
        called("update", service)
    }

    async fn unregister(&mut self, service: &eos_mdns::Service) -> std::io::Result<()> {
        called("unregister", service)
    }

    async fn serve(&mut self, time: Duration) {
        tokio::time::sleep(time).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn the_announcement_starts_and_ends_with_the_server() {
    let world = support::World::new("mdns");
    let (owner, app, settings) = start(&world, Pins::new(0)).await;
    // The fixture process announces nothing.
    assert!(settings.borrow().mdns.is_none());
    let read = || owner.call(|state| crate::mdns::settings(&state.config));
    let default = read().await.unwrap();
    assert!(default.enabled);
    assert_eq!(default.eosdash_port, None);
    let body = serde_json::json!({"server": {
        "port": 8600, "eosdash_port": 8700, "mdns_host": "192.0.2.1", "host": "127.0.0.1",
    }});
    let changed = app.handle(request("PUT", CONFIG, &body.to_string())).await;
    assert_eq!(changed.status, 200);
    let log = Arc::new(Logger::new(None));
    let mut settings = read().await.unwrap();
    settings.eosdash_port = Some(settings.port);
    let folder = settings.data_folder.clone();
    // An address with a zone can not be announced. It must not become none, which would
    // announce the addresses found on the machine.
    let body = r#"{"server": {"mdns_host": "2001:db8::1%eth0"}}"#;
    assert_eq!(app.handle(request("PUT", CONFIG, body)).await.status, 200);
    let zone = read().await.unwrap().mdns_host;
    assert_eq!(zone.as_deref(), Some("2001:db8::1%eth0"));
    let disabled = eos_mdns::Settings {
        enabled: false,
        ..settings.clone()
    };
    assert!(crate::mdns::start::<Announced>(disabled, log.clone()).is_none());
    let running = crate::mdns::start::<Announced>(settings, log).unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while CALLS.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    running.stop().await;
    let calls = std::mem::take(&mut *CALLS.lock().unwrap());
    let service = r#"8600 [192.0.2.1] ("eosdash_port", "8600")"#;
    assert_eq!(
        calls,
        [
            format!("register {service}"),
            format!("unregister {service}")
        ]
    );
    assert!(folder.join("instance_id").is_file());
}

mod stop;
