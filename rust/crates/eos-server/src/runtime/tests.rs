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
    tokio::time::timeout(Duration::from_secs(1), app.handle(request("GET", path, "")))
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
        let direct = reply
            .and_then(|r| render_reply(r, &ResponseModel::None, row.2))
            .unwrap_or_else(|raised| app.raised(&raised, &request("GET", path, "")));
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
            state
                .data
                .prediction
                .set_updater("ElecPriceImport", move |_| {
                    if let Some((entered, wait)) = gate.take() {
                        let _ = entered.send(());
                        let _ = wait.blocking_recv();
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
    let inputs = world.inputs(
        vec![
            ("EOS_DIR".into(), world.text.clone()),
            ("EOS_CONFIG_DIR".into(), world.text.clone()),
        ],
        Dict::new(),
    );
    let (publish, settings) = watch::channel(Settings::initial());
    let owner = Worker::start_inner(
        move || {
            eos_time::context::with_context(pins.context(), || {
                Application::open(
                    inputs,
                    Some(pins),
                    Arc::new(Logger::new(None)),
                    publish,
                    watch::channel(None).0,
                )
            })
        },
        true,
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
                Notifications::with_sender(state.log.clone(), move |_| {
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
    let config = configure(&app, exchanges).await;
    let initial = check_routes(&owner, &app, 404).await;
    assert_eq!(initial[CONFIG], config);
    let mut notifications = notified_plans(&owner).await;
    let (started, release) = block_provider(&owner).await;
    let life = lifecycle::lifespan(&owner, settings);
    let JobFn::Async(schedule) = &life.jobs[5] else {
        panic!("expected scheduled EMS job")
    };
    let run = tokio::spawn(schedule());
    tokio::time::timeout(Duration::from_secs(3), started)
        .await
        .unwrap()
        .unwrap();
    for (path, expected) in &initial {
        assert_eq!(&read(&app, path).await, expected, "{path}");
    }
    release.send(()).unwrap();
    run.await.unwrap().unwrap();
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
    let before_failure = check_routes(&owner, &app, 200).await;
    let failed = exchanges
        .iter()
        .find(|x| x["label"] == "run with an unknown changed device")
        .unwrap();
    assert_eq!(app.handle(recorded(failed)).await.status, 422);
    assert_eq!(check_routes(&owner, &app, 200).await, before_failure);
}
