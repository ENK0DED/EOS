//! The whole server on a loopback port: requests, background jobs, save and stop while a
//! forecast provider hangs.

use super::*;
use crate::{
    launch::Server,
    lifecycle::{Exit, Limits},
};
use eos_http::{lifespan::Lifespan, wire::ServerConfig};
use eos_requests::Transport;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

const SHUTDOWN: &str = "/v1/admin/server/shutdown";
const UPDATE: &str = "/v1/prediction/update";
const RUN: &str = "/v1/energy-management/run";
const KEY: &str = "bat1-soc-factor";
const SOC: &str = "datetime=2026-09-16T08:15:00Z&key=bat1-soc-factor";
const SAVES: [&str; 2] = ["autosave_config", "save_measurements"];
const WAITING: [&str; 2] = ["save_predictions", "manage_energy"];
const SHORT: Duration = Duration::from_millis(300);
const LONG: Duration = Duration::from_secs(20);

struct Running {
    owner: Worker<Application>,
    port: u16,
    exit: watch::Receiver<Option<Exit>>,
    server: JoinHandle<std::io::Result<()>>,
    seconds: Arc<AtomicU32>,
    world: support::World,
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    tokio::time::timeout(LONG, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

/// The status and the body of an answer, `None` if the server ended the connection.
async fn send(port: u16, method: &str, target: &str, body: &str) -> Option<(u16, Json)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let head = format!(
        "{method} {target} HTTP/1.1\r\nhost: eos\r\nconnection: close\r\n\
         content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(head.as_bytes()).await.ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).unwrap_or(Json::Null)))
}

impl Running {
    /// `predictions` is the limit of a save that has to wait for the hanging provider.
    async fn start(name: &str, predictions: Duration, database: bool) -> Self {
        let world = support::World::new(name);
        let provider = if database { r#""SQLite""# } else { "null" };
        let settings = format!(
            r#"{{"general": {{"version": "{}"}}, "logging": {{"file_level": "INFO"}},
                "database": {{"provider": {provider}}}}}"#,
            crate::startup::EOS_VERSION
        );
        std::fs::write(world.root.join("EOS.config.json"), settings).unwrap();
        let trace: Json = serde_json::from_str(include_str!(
            "../../../../../../parity/rest/golden/e/configured.json"
        ))
        .unwrap();
        let pins = Pins::new(instant_us(trace["setup"]["now"].as_str().unwrap()).unwrap());
        let (owner, app, settings) = start(&world, pins.clone()).await;
        configure(&app, trace["exchanges"].as_array().unwrap()).await;
        // Its adapter cannot be reached here, so each call of it counts an error.
        let node_red = r#"{"adapter":{"provider":["NodeRED"]}}"#;
        let put = app.handle(request("PUT", CONFIG, node_red)).await;
        assert_eq!(put.status, 200);
        let limits = Limits {
            configuration: LONG,
            measurements: LONG,
            predictions,
            cache: LONG,
            restart: 2 * SHORT,
        };
        let (log, exit) = owner
            .call(|state| (state.log.clone(), state.stop.subscribe()))
            .await
            .unwrap();
        let life: Lifespan = lifecycle::lifespan_with(&owner, settings, log.clone(), limits);
        let seconds = Arc::new(AtomicU32::new(1_000_000));
        let clock = seconds.clone();
        let server = Server {
            owner: owner.clone(),
            life,
            clock: Arc::new(move || clock.load(Ordering::Relaxed).into()),
            log,
            pins: Some(pins),
            stopping: exit.clone(),
            ending: Arc::new(AtomicBool::new(false)),
            announce: None,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = Arc::try_unwrap(app).ok().unwrap();
        let server = tokio::spawn(server.run(app, async move {
            let config = ServerConfig {
                shutdown_timeout: Some(SHORT),
                ..ServerConfig::default()
            };
            Ok((vec![listener], config))
        }));
        let running = Self {
            owner,
            port,
            exit,
            server,
            seconds,
            world,
        };
        assert_eq!(running.send("GET", "/v1/health", "").await.0, 200);
        running
    }

    async fn send(&self, method: &str, target: &str, body: &str) -> (u16, Json) {
        tokio::time::timeout(LONG, send(self.port, method, target, body))
            .await
            .unwrap_or_else(|_| panic!("{method} {target} waited for the owner"))
            .unwrap()
    }

    /// Lets the provider hang in the next update, which `start` begins.
    async fn hang(&self, begin: impl FnOnce()) -> oneshot::Sender<()> {
        let (entered, release) = block_provider(&self.owner).await;
        begin();
        tokio::time::timeout(LONG, entered).await.unwrap().unwrap();
        release
    }

    /// Lets the provider hang in the update for a client.
    async fn hang_in(
        &self,
        target: &'static str,
    ) -> (oneshot::Sender<()>, JoinHandle<Option<(u16, Json)>>) {
        let (port, mut client) = (self.port, None);
        let release = self
            .hang(|| client = Some(tokio::spawn(send(port, "POST", target, "{}"))))
            .await;
        (release, client.unwrap())
    }

    /// Starts all background jobs that do not run yet.
    fn tick(&self) {
        self.seconds.fetch_add(100_000, Ordering::Relaxed);
        self.owner.monitor.manager().tick().unwrap();
    }

    /// How often each of the jobs has ended.
    fn runs<const N: usize>(&self, jobs: [&str; N]) -> [u64; N] {
        let rows = self.owner.monitor.manager().diagnostics();
        jobs.map(|name| {
            let mut rows = rows.as_array().unwrap().iter();
            let row = rows.find(|row| row["name"] == name).unwrap();
            row["runs"].as_u64().unwrap()
        })
    }

    fn file(&self, name: &str) -> PathBuf {
        self.world.root.join(name)
    }

    fn interval_on_disk(&self) -> Json {
        let text = std::fs::read(self.file("EOS.config.json")).unwrap();
        serde_json::from_slice::<Json>(&text).unwrap()["ems"]["interval"].clone()
    }

    /// The last state of charge in the measurement file.
    fn soc_on_disk(&self) -> Json {
        let text = std::fs::read(self.file("measurement.json")).unwrap();
        let document: Json = serde_json::from_slice(&text).unwrap();
        document["records"].as_array().unwrap().last().unwrap()["configured_data"][KEY].clone()
    }

    async fn ended(&mut self) {
        tokio::time::timeout(LONG, &mut self.server)
            .await
            .expect("the stop waited for the owner")
            .unwrap()
            .unwrap();
    }

    fn logged(&self, text: &str) -> bool {
        std::fs::read_to_string(self.file("output/eos.log"))
            .unwrap_or_default()
            .contains(text)
    }
}

#[tokio::test]
async fn a_stop_saves_what_was_answered_while_a_provider_hangs() {
    for database in [false, true] {
        let mut eos = Running::start("stop-hanging", SHORT, database).await;
        let put = eos.send("PUT", "/v1/config/ems/interval", "607").await;
        assert_eq!(put.0, 200);
        let soc = format!("/v1/measurement/value?{SOC}&value=0.61");
        assert_eq!(eos.send("PUT", &soc, "").await.0, 200);
        let (_release, client) = eos.hang_in(UPDATE).await;
        // Accepted, but never answered with success.
        let late = tokio::spawn(send(eos.port, "PUT", "/v1/config/ems/interval", "608"));
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        eos.ended().await;
        assert!(client.await.unwrap().is_none());
        assert!(late.await.unwrap().is_none_or(|(status, _)| status == 503));
        assert_eq!(*eos.exit.borrow(), Some(Exit::Stop));
        assert!(eos.logged("The save of the predictions did not end in time"));
        assert!(!eos.logged("The save of the measurements did not end in time"));
        assert!(eos.file("cache/cachefilestore.json").is_file());
        assert_eq!(eos.interval_on_disk(), 607.0);
        // The next process has the measurement. The provider of the former one still hangs.
        let (next, app, _) = start(&eos.world, Pins::new(0)).await;
        next.call(|state| state.data.stores().load().unwrap())
            .await
            .unwrap();
        let read = app
            .handle(request(
                "GET",
                &format!("/v1/measurement/series?key={KEY}"),
                "",
            ))
            .await;
        let values = json(&read)["data"].as_object().unwrap().clone();
        assert_eq!(values.values().next_back().unwrap(), 0.61, "{database}");
    }
}

#[tokio::test]
async fn periodic_saves_do_not_wait_for_a_prediction_update() {
    let eos = Running::start("periodic-saves", LONG, false).await;
    for (round, interval, soc) in [(1, "607", 0.61), (2, "608", 0.62)] {
        let put = eos.send("PUT", "/v1/config/ems/interval", interval).await;
        assert_eq!(put.0, 200);
        let value = format!("/v1/measurement/value?{SOC}&value={soc}");
        assert_eq!(eos.send("PUT", &value, "").await.0, 200);
        let (release, client) = eos.hang_in(UPDATE).await;
        eos.tick();
        eventually("the jobs waited for the update", || {
            eos.runs(SAVES) == [round; 2]
        })
        .await;
        assert_eq!(eos.interval_on_disk().to_string(), format!("{interval}.0"));
        assert_eq!(eos.soc_on_disk(), soc);
        assert_eq!(eos.runs(WAITING), [round - 1; 2]);
        release.send(()).unwrap();
        assert_eq!(client.await.unwrap().unwrap().0, 200);
        eventually("the other jobs did not end", || {
            eos.runs(WAITING) == [round; 2]
        })
        .await;
    }
    // The file is one of EOS, not an edit of the user, and the owner saves it as before.
    assert_eq!(
        eos.send("PUT", "/v1/config/ems/interval", "609").await.0,
        200
    );
    let value = format!("/v1/measurement/value?{SOC}&value=0.63");
    assert_eq!(eos.send("PUT", &value, "").await.0, 200);
    eos.tick();
    eventually("the jobs did not end", || eos.runs(SAVES) == [3; 2]).await;
    assert_eq!(eos.interval_on_disk(), 609.0);
    assert_eq!(eos.soc_on_disk(), 0.63);
    assert!(!eos.logged("was changed since EOS last"));
}

#[tokio::test]
async fn a_stop_ends_a_run_without_a_plan_or_a_dispatch() {
    for scheduled in [false, true] {
        let mut eos = Running::start("stop-run", SHORT, false).await;
        let release = if scheduled {
            eos.hang(|| eos.tick()).await
        } else {
            eos.hang_in(RUN).await.0
        };
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        eos.ended().await;
        release.send(()).unwrap();
        let (plan, runtime) = eos
            .owner
            .call(|state| {
                (
                    state.ems.planning_outcome().is_some(),
                    state.monitor.status(0),
                )
            })
            .await
            .unwrap();
        let runtime = json(&render_reply(runtime.unwrap(), &ResponseModel::None, "").unwrap());
        assert!(!plan);
        assert_eq!(runtime["stage"], "IDLE");
        assert!(runtime["running"].is_null());
        assert!(runtime["last_run_at"].is_null());
        assert!(runtime["dispatch_errors"].is_null(), "{runtime}");
        // A cancelled run is no failed one, nor is the provider it was waiting for.
        assert!(!eos.logged("request refused"));
        assert!(!eos.logged("Energy management failed"));
        assert!(!eos.file("output/ems-reports").exists());
    }
}

#[tokio::test]
async fn a_restart_saves_before_its_answer_and_a_stop_replaces_it() {
    for stop in [false, true] {
        let mut eos = Running::start("restart", SHORT, false).await;
        assert_eq!(
            eos.send("PUT", "/v1/config/ems/interval", "607").await.0,
            200
        );
        let value = format!("/v1/measurement/value?{SOC}&value=0.61");
        assert_eq!(eos.send("PUT", &value, "").await.0, 200);
        let (release, client) = eos.hang_in(UPDATE).await;
        let (status, answer) = eos.send("POST", RESTART, "").await;
        assert_eq!(
            (status, &answer["message"]),
            (200, &"Restarting EOS...".into())
        );
        assert_eq!(eos.interval_on_disk(), 607.0);
        assert_eq!(eos.soc_on_disk(), 0.61);
        for refused in [("POST", RESTART), ("GET", "/v1/config/ems/interval")] {
            assert_eq!(eos.send(refused.0, refused.1, "").await.0, 503);
        }
        // Accepted operations end while the server waits.
        release.send(()).unwrap();
        assert_eq!(client.await.unwrap().unwrap().0, 200);
        if stop {
            let (status, answer) = eos.send("POST", SHUTDOWN, "").await;
            assert_eq!(
                (status, &answer["message"]),
                (200, &"Stopping EOS...".into())
            );
        }
        eos.ended().await;
        let folder = Some(eos.world.text.clone());
        let restart = Exit::Restart {
            data: folder.clone(),
            config: folder,
        };
        let exit = eos.exit.borrow().clone();
        assert_eq!(exit, Some(if stop { Exit::Stop } else { restart }));
    }
}

/// Answers every request with the state of a sensor. The first one whose URL contains
/// `part` hangs before.
struct Sensors {
    part: &'static str,
    gate: std::sync::Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
    sent: AtomicU32,
}

impl Sensors {
    fn new(part: &'static str) -> (Arc<Self>, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered, asked) = oneshot::channel();
        let (release, wait) = oneshot::channel();
        let sensors = Self {
            part,
            gate: std::sync::Mutex::new(Some((entered, wait))),
            sent: AtomicU32::new(0),
        };
        (Arc::new(sensors), asked, release)
    }
}

impl Transport for Sensors {
    fn send(
        &self,
        _: &mut eos_requests::Pools,
        request: &eos_requests::PreparedRequest,
        _: &eos_requests::Timeout,
    ) -> eos_requests::Result<eos_requests::Reply> {
        self.sent.fetch_add(1, Ordering::Relaxed);
        if request.url.contains(self.part)
            && let Some((entered, wait)) = self.gate.lock().unwrap().take()
        {
            let _ = entered.send(());
            let _ = wait.blocking_recv();
        }
        let body = br#"{"state": "55", "attributes": {"unit_of_measurement": "%"}}"#;
        Ok(eos_requests::Reply {
            status: 200,
            reason: "OK".into(),
            headers: eos_requests::Headers::default(),
            body: eos_requests::Body::content(body.to_vec()),
        })
    }
}

/// Counts the connections and reaches no broker.
struct Broker(Arc<AtomicU32>);

impl eos_mqtt::Connect for Broker {
    fn connect(
        &self,
        _: eos_mqtt::Options,
        _: eos_mqtt::Listener,
    ) -> std::io::Result<Box<dyn eos_mqtt::Connection>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Err(std::io::Error::other("offline"))
    }

    fn monotonic(&self) -> Duration {
        Duration::ZERO
    }
}

impl Running {
    /// Uses `sensors` for all requests, below the check of the stop as in `Application::open`.
    /// The result counts the connections to the MQTT broker.
    async fn connect(&self, sensors: &Arc<Sensors>, adapters: &str) -> Arc<AtomicU32> {
        let put = self.send("PUT", CONFIG, adapters).await;
        assert_eq!(put.0, 200, "{}", put.1);
        let connections = Arc::new(AtomicU32::new(0));
        let (transport, count) = (sensors.clone(), connections.clone());
        self.owner
            .call(move |state| {
                let monitor = state.monitor.clone();
                state.connections.transport = Arc::new(crate::services::Stoppable {
                    transport,
                    monitor: monitor.clone(),
                });
                let log = crate::services::broker_log(&state.log);
                state.connections.adapter =
                    eos_adapter::Adapter::new(None, Arc::new(Broker(count)), log)
                        .stopped_by(Arc::new(move || monitor.cancelled()));
                state.supervisor_token = Some("test-only".into());
            })
            .await
            .unwrap();
        connections
    }

    async fn put_values(&self) {
        let put = self.send("PUT", "/v1/config/ems/interval", "607").await;
        assert_eq!(put.0, 200);
        let value = format!("/v1/measurement/value?{SOC}&value=0.61");
        assert_eq!(self.send("PUT", &value, "").await.0, 200);
    }
}

#[tokio::test]
async fn a_stop_does_not_wait_for_the_adapters_and_delivers_nothing_more() {
    let read = r#"{"adapter": {"provider": ["HomeAssistant", "NodeRED"], "homeassistant": {
        "base_url": "http://127.0.0.1:1", "token": "test-only", "device_measurement_entity_ids":
        {"bat1-soc-factor": "sensor.first", "bat2-soc-factor": "sensor.second",
        "bat3-soc-factor": "sensor.third"}}}}"#;
    let deliver = r#"{"adapter": {"provider": ["NodeRED", "MQTT"],
        "mqtt": {"host": "127.0.0.1"}}}"#;
    for (adapters, part, soc, requests) in [
        (read, "sensor.second", 0.55, 2),
        (deliver, "control_dispatch", 0.61, 2),
    ] {
        let reads = adapters == read;
        let limit = if reads { LONG } else { SHORT };
        let mut eos = Running::start("stop-adapters", limit, false).await;
        let (sensors, asked, release) = Sensors::new(part);
        let connections = eos.connect(&sensors, adapters).await;
        eos.put_values().await;
        let client = tokio::spawn(send(eos.port, "POST", RUN, "{}"));
        tokio::time::timeout(LONG, asked).await.unwrap().unwrap();
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        assert!(client.await.unwrap().is_none());
        if reads {
            // Saved while the second sensor hangs. What the first one sent follows.
            eventually("the save waited for the adapter", || {
                eos.file("measurement.json").is_file()
            })
            .await;
            assert_eq!(eos.soc_on_disk(), 0.61);
            release.send(()).unwrap();
            eos.ended().await;
        } else {
            eos.ended().await;
            release.send(()).unwrap();
        }
        assert_eq!(eos.interval_on_disk(), 607.0);
        let (plan, runtime) = eos
            .owner
            .call(|state| {
                let runtime = state.monitor.status(0);
                (state.ems.planning_outcome().is_some(), runtime)
            })
            .await
            .unwrap();
        let runtime = json(&render_reply(runtime.unwrap(), &ResponseModel::None, "").unwrap());
        assert_eq!(eos.soc_on_disk(), soc);
        assert_eq!(plan, !reads);
        assert_eq!(runtime["stage"], "IDLE");
        assert!(runtime["dispatch_errors"].is_null(), "{runtime}");
        assert_eq!(sensors.sent.load(Ordering::Relaxed), requests);
        assert_eq!(connections.load(Ordering::Relaxed), 0);
        assert!(!eos.logged("Home Assistant"));
        assert!(!eos.logged("Energy management failed"));
    }
}

#[tokio::test]
async fn requests_and_a_stop_do_not_wait_for_the_location_of_home_assistant() {
    let mut eos = Running::start("location", SHORT, false).await;
    let (sensors, asked, release) = Sensors::new("/api/config");
    eos.connect(&sensors, "{}").await;
    let location = tokio::spawn(send(eos.port, "GET", "/v1/homeassistant/location", ""));
    tokio::time::timeout(LONG, asked).await.unwrap().unwrap();
    eos.put_values().await;
    assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
    eos.ended().await;
    assert!(location.await.unwrap().is_none());
    assert_eq!(eos.interval_on_disk(), 607.0);
    assert_eq!(eos.soc_on_disk(), 0.61);
    assert!(!eos.logged("did not end in time"));
    release.send(()).unwrap();
}
