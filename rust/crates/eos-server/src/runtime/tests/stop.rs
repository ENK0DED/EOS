//! The whole server on a loopback port: requests, background jobs, save and stop while a
//! forecast provider hangs.

use super::*;
use crate::{
    launch::Server,
    lifecycle::{Exit, Limits},
};
use eos_http::{lifespan::Lifespan, wire::ServerConfig};
use eos_requests::{Fixture, Fixtures, Transport};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU32, Ordering},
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
    send_as(port, "", method, target, body).await
}

/// [`send`] with the operation ID `id`, none if it is empty.
async fn send_as(
    port: u16,
    id: &str,
    method: &str,
    target: &str,
    body: &str,
) -> Option<(u16, Json)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let head = format!(
        "{method} {target} HTTP/1.1\r\nhost: eos\r\nconnection: close\r\n\
         content-type: application/json\r\n{}content-length: {}\r\n\r\n{body}",
        if id.is_empty() {
            String::new()
        } else {
            format!("idempotency-key: {id}\r\n")
        },
        body.len()
    );
    stream.write_all(head.as_bytes()).await.ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.ok()?;
    let (head, body) = answer.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    Some((status, serde_json::from_str(body).unwrap_or(Json::Null)))
}

fn limits(predictions: Duration) -> Limits {
    Limits {
        configuration: LONG,
        measurements: LONG,
        predictions,
        cache: LONG,
        restart: LONG,
    }
}

impl Running {
    /// `predictions` is the limit of a save that has to wait for the hanging provider.
    async fn start(name: &str, predictions: Duration, database: bool) -> Self {
        Self::start_with(name, limits(predictions), database).await
    }

    async fn start_with(name: &str, limits: Limits, database: bool) -> Self {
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
            ending: watch::Sender::new(false),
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

    fn on_disk(&self) -> Json {
        let text = std::fs::read(self.file("EOS.config.json")).unwrap();
        serde_json::from_slice(&text).unwrap()
    }

    fn interval_on_disk(&self) -> Json {
        self.on_disk()["ems"]["interval"].clone()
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

    /// The last value of a measurement for the next process, while this one still runs.
    async fn stored(&self, key: &str) -> Json {
        let (next, app, _) = start(&self.world, Pins::new(0)).await;
        next.call(|state| state.data.stores().load().unwrap())
            .await
            .unwrap();
        let series = format!("/v1/measurement/series?key={key}");
        let values = json(&app.handle(request("GET", &series, "")).await);
        let values = values["data"].as_object();
        let last = values.and_then(|values| values.values().next_back());
        last.cloned().unwrap_or_default()
    }

    /// Whether the saves of the background jobs failed when they ran next.
    async fn save_fails(&self) -> [bool; 2] {
        let before = self.runs(SAVES);
        self.tick();
        eventually("the jobs waited for the operation", || {
            let runs = self.runs(SAVES);
            runs[0] > before[0] && runs[1] > before[1]
        })
        .await;
        let rows = self.owner.monitor.manager().diagnostics();
        SAVES.map(|name| {
            let mut rows = rows.as_array().unwrap().iter();
            rows.find(|row| row["name"] == name).unwrap()["failed"] == true
        })
    }

    /// `settings_saved` and `settings_pending`.
    async fn settings(&self) -> [bool; 2] {
        let runtime = self.send("GET", "/v1/runtime", "").await.1;
        ["settings_saved", "settings_pending"].map(|name| runtime[name].as_bool().unwrap())
    }

    /// Replaces the configuration file by a folder, or puts it back.
    fn block_file(&self, block: bool) {
        let (config, aside) = (self.file("EOS.config.json"), self.file("aside"));
        if block {
            std::fs::rename(&config, &aside).unwrap();
            std::fs::create_dir(&config).unwrap();
        } else {
            std::fs::remove_dir(&config).unwrap();
            std::fs::rename(&aside, &config).unwrap();
        }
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
        assert_eq!(eos.stored(KEY).await, 0.61, "{database}");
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
        assert_eq!(eos.settings().await, [false, false]);
        eos.tick();
        eventually("the jobs waited for the update", || {
            eos.runs(SAVES) == [round; 2]
        })
        .await;
        assert_eq!(eos.settings().await, [true, false]);
        assert_eq!(eos.interval_on_disk().to_string(), format!("{interval}.0"));
        assert_eq!(eos.soc_on_disk(), soc);
        assert_eq!(eos.runs(WAITING), [round - 1; 2]);
        release.send(()).unwrap();
        assert_eq!(client.await.unwrap().unwrap().0, 200);
        eventually("the other jobs did not end", || {
            eos.runs(WAITING) == [round; 2]
        })
        .await;
        assert_eq!(eos.settings().await, [true, false]);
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
async fn the_measurement_file_is_only_written_for_a_change() {
    use std::os::unix::fs::MetadataExt;
    let eos = Running::start("measurement-file", LONG, false).await;
    eos.put_values().await;
    // Every write replaces the file.
    let file = || std::fs::metadata(eos.file("measurement.json")).map_or(0, |file| file.ino());
    let before = file();
    let read = eos.send("GET", "/v1/config/ems/interval", "").await;
    assert_eq!(read.0, 200);
    assert_eq!(file(), before);
    // The next change saves the measurements first, without waiting for a job.
    let put = eos.send("PUT", "/v1/config/ems/interval", "608").await;
    assert_eq!(put.0, 200);
    assert_eq!(eos.soc_on_disk(), 0.61);
    // The end of the process has nothing left to write.
    let saved = file();
    eos.owner
        .call(|app| app.perform(lifecycle::Operation::Exit).unwrap())
        .await
        .unwrap();
    assert_eq!(file(), saved);
}

#[tokio::test]
async fn the_runtime_tells_whether_the_file_holds_the_settings() {
    let eos = Running::start("settings-saved", LONG, false).await;
    let (interval, file) = ("/v1/config/ems/interval", "/v1/config/file");
    let runtime = async || eos.send("GET", "/v1/runtime", "").await.1;
    assert_eq!(eos.settings().await, [false, false]);
    assert_eq!(eos.send("PUT", file, "").await.0, 200);
    assert_eq!(eos.settings().await, [true, false]);
    std::fs::copy(eos.file("EOS.config.json"), eos.file("EOS.config.first")).unwrap();
    // A value, a merge, and a rejected value.
    for (target, body) in [(interval, "607"), (CONFIG, r#"{"ems": {"interval": 608}}"#)] {
        assert_eq!(eos.send("PUT", target, body).await.0, 200);
        assert_eq!(eos.settings().await, [false, false]);
        assert_eq!(eos.send("PUT", file, "").await.0, 200);
        assert_eq!(eos.settings().await, [true, false]);
    }
    assert_eq!(eos.send("PUT", interval, r#""x""#).await.0, 400);
    assert_eq!(eos.settings().await, [true, false]);
    // The settings are the saved ones again, but meanwhile the file was edited and loaded.
    let edit = |from, to| {
        let path = eos.file("EOS.config.json");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from));
        std::fs::write(path, text.replace(from, to)).unwrap();
    };
    edit("608.0", "700.0");
    assert_eq!(eos.send("PUT", interval, "609").await.0, 200);
    assert_eq!(
        eos.send("PUT", CONFIG, r#"{"ems": {"interval": 608}}"#)
            .await
            .0,
        200
    );
    assert_eq!(eos.settings().await, [false, false]);
    assert_eq!(eos.send("PUT", interval, "700").await.0, 200);
    assert_eq!(eos.settings().await, [true, false]);
    // A failed save, by a request and by the job. The next one is the job, or the request.
    for (value, by_request) in [("610", true), ("609", false)] {
        assert_eq!(eos.send("PUT", interval, value).await.0, 200);
        eos.block_file(true);
        assert_eq!(eos.send("PUT", file, "").await.0, 500);
        assert_eq!(eos.settings().await, [false, false]);
        assert_eq!(eos.save_fails().await, [true, false]);
        assert_eq!(runtime().await["save_failed"], true);
        assert_eq!(eos.settings().await, [false, false]);
        eos.block_file(false);
        if by_request {
            assert_eq!(eos.send("PUT", file, "").await.0, 200);
        } else {
            assert_eq!(eos.save_fails().await, [false; 2]);
        }
        let after = runtime().await;
        assert_eq!(after["save_failed"], false);
        assert!(after["last_save_at"].is_string());
        assert_eq!(eos.settings().await, [true, false]);
    }
    // A restore that waits for its turn, without its client.
    let (release, client) = eos.hang_in(UPDATE).await;
    let revert = "/v1/config/revert?backup_id=first";
    let restore = tokio::spawn(send(eos.port, "PUT", revert, ""));
    tokio::time::timeout(LONG, async { while !eos.settings().await[1] {} })
        .await
        .expect("the restore was not accepted");
    restore.abort();
    assert!(restore.await.unwrap_err().is_cancelled());
    assert_eq!(eos.settings().await, [true, true]);
    assert_eq!(
        eos.send("GET", CONFIG, "").await.1["ems"]["interval"],
        609.0
    );
    release.send(()).unwrap();
    assert_eq!(client.await.unwrap().unwrap().0, 200);
    tokio::time::timeout(LONG, async { while eos.settings().await[1] {} })
        .await
        .expect("the restore did not end");
    assert_ne!(
        eos.send("GET", CONFIG, "").await.1["ems"]["interval"],
        609.0
    );
    assert_eq!(eos.settings().await, [false, false]);
    // A reset takes the settings of the file, also of an edited one.
    edit("609.0", "701.0");
    assert_eq!(eos.send("POST", "/v1/config/reset", "").await.0, 200);
    assert_eq!(
        eos.send("GET", CONFIG, "").await.1["ems"]["interval"],
        701.0
    );
    assert_eq!(eos.settings().await, [true, false]);
    // The file cannot hold a null in place of a default, so no save keeps it, neither one by
    // a request nor one by the job.
    let latitude = "/v1/config/general/latitude";
    assert_eq!(eos.send("PUT", latitude, "52.52").await.0, 200);
    assert_eq!(eos.send("PUT", file, "").await.0, 200);
    assert_eq!(eos.settings().await, [true, false]);
    for (value, undo) in [
        ("611", ("PUT", latitude, "52.52")),
        ("612", ("POST", "/v1/config/reset", "")),
    ] {
        assert_eq!(eos.send("PUT", latitude, "null").await.0, 200);
        assert_eq!(eos.settings().await, [false, false]);
        assert_eq!(eos.send("PUT", interval, value).await.0, 200);
        if undo.0 == "PUT" {
            assert_eq!(eos.send("PUT", file, "").await.0, 200);
        } else {
            let (release, client) = eos.hang_in(UPDATE).await;
            assert_eq!(eos.save_fails().await, [false; 2]);
            assert_eq!(eos.settings().await, [false, false]);
            release.send(()).unwrap();
            assert_eq!(client.await.unwrap().unwrap().0, 200);
        }
        assert_eq!(eos.interval_on_disk().to_string(), format!("{value}.0"));
        assert_eq!(eos.settings().await, [false, false]);
        assert_eq!(eos.send(undo.0, undo.1, undo.2).await.0, 200);
        assert_eq!(eos.send("GET", latitude, "").await.1, 52.52);
        assert_eq!(eos.settings().await, [true, false]);
    }
}

#[tokio::test]
async fn settings_of_the_environment_count_as_saved_until_they_are_changed() {
    let world = support::World::new("settings-environment");
    let environ = [
        ("EOS_CACHE__CLEANUP_INTERVAL", "45"),
        ("EOS_OPTIMIZATION__ALGORITHM", "GENETIC0"),
    ];
    let (_owner, app, _) = start_with(&world, None, &environ).await;
    let saved = async || json(&read(&app, "/v1/runtime").await)["settings_saved"].clone();
    let send = async |target, body| {
        let answer = app.handle(request("PUT", target, body)).await;
        assert_eq!(answer.status, 200, "{}", json(&answer));
    };
    let (cleanup, file) = ("/v1/config/cache/cleanup_interval", "/v1/config/file");
    assert_eq!(json(&read(&app, cleanup).await), 45.0);
    assert_eq!(saved().await, true);
    send(file, "").await;
    assert_eq!(saved().await, true);
    // Another setting is saved next to them.
    send("/v1/config/ems/interval", "607").await;
    assert_eq!(saved().await, false);
    send(file, "").await;
    assert_eq!(saved().await, true);
    // At the next load the environment has priority over the file.
    send(cleanup, "50").await;
    assert_eq!(saved().await, false);
    send(file, "").await;
    assert_eq!(saved().await, false);
    send(cleanup, "45").await;
    assert_eq!(saved().await, true);
}

#[tokio::test]
async fn a_stop_ends_a_run_without_a_plan_or_a_dispatch() {
    for operation in ["", RUN, UPDATE, "/v1/prediction/update/ElecPriceImport"] {
        let mut eos = Running::start("stop-run", SHORT, false).await;
        let release = if operation.is_empty() {
            eos.hang(|| eos.tick()).await
        } else {
            eos.hang_in(operation).await.0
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
        assert!(!eos.logged("Prediction update failed"), "{operation}");
        assert!(!eos.logged("Energy management failed"));
        assert!(!eos.file("output/ems-reports").exists());
    }
}

#[tokio::test]
async fn a_restart_saves_before_its_answer_and_a_stop_replaces_it() {
    for stop in [false, true] {
        let limits = Limits {
            // The stop ends the pause, however long the requests before it take.
            restart: if stop { LONG } else { SHORT },
            ..limits(SHORT)
        };
        let mut eos = Running::start_with("restart", limits, false).await;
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
        if stop {
            for refused in [("POST", RESTART), ("GET", "/v1/config/ems/interval")] {
                assert_eq!(eos.send(refused.0, refused.1, "").await.0, 503);
            }
            // Accepted operations end while the server waits.
            release.send(()).unwrap();
            assert_eq!(client.await.unwrap().unwrap().0, 200);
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
        let body = br#"{"state": "55", "attributes": {"unit_of_measurement": "%"}, "data": {"host": "127.0.0.1"}}"#;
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
                let checkpoint = monitor.checkpoint.clone();
                state.connections.transport = Arc::new(crate::services::Stoppable {
                    transport,
                    monitor: monitor.clone(),
                });
                let log = crate::services::broker_log();
                state.connections.adapter = eos_adapter::Adapter::new(
                    Some("test-only".into()),
                    Arc::new(Broker(count)),
                    log,
                )
                .stopped_by(Arc::new(move || monitor.cancelled()))
                .reporting(Arc::new(move |config, measurement| {
                    checkpoint.refresh(config, measurement);
                }));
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
        "bat3-soc-factor": "sensor.third"}, "load_emr_entity_ids": ["sensor.meter"]}}}"#;
    let deliver = r#"{"adapter": {"provider": ["NodeRED", "MQTT"],
        "mqtt": {"host": "127.0.0.1"}}}"#;
    let ask = r#"{"adapter": {"provider": ["NodeRED", "MQTT"], "mqtt": {"host": null}}}"#;
    for (adapters, part, soc, requests, database) in [
        (read, "sensor.second", 0.55, 2, false),
        (read, "sensor.second", 0.55, 2, true),
        (deliver, "control_dispatch", 0.61, 2, false),
        (ask, "supervisor/services/mqtt", 0.61, 3, false),
    ] {
        let reads = adapters == read;
        let limit = if reads { LONG } else { SHORT };
        let mut eos = Running::start("stop-adapters", limit, database).await;
        let (sensors, asked, release) = Sensors::new(part);
        let connections = eos.connect(&sensors, adapters).await;
        eos.put_values().await;
        let client = tokio::spawn(send(eos.port, "POST", RUN, "{}"));
        tokio::time::timeout(LONG, asked).await.unwrap().unwrap();
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        assert!(client.await.unwrap().is_none());
        if reads {
            // Saved while the second sensor hangs, also what the first one sent and the key of
            // the meter. The late answer of the second one is not used.
            eventually("the save waited for the adapter", || {
                eos.on_disk()["measurement"]["load_emr_keys"][0] == "sensor.meter"
            })
            .await;
            tokio::time::timeout(LONG, async { while eos.stored(KEY).await != soc {} })
                .await
                .expect("the first reading was not saved");
            release.send(()).unwrap();
            eos.ended().await;
            assert_eq!(eos.stored("bat2-soc-factor").await, Json::Null);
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
        assert_eq!(eos.stored(KEY).await, soc);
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
async fn requests_and_a_stop_do_not_wait_for_an_answer_of_home_assistant() {
    for (name, path, part) in [
        ("location", "/v1/homeassistant/location", "/api/config"),
        ("home", crate::home::PATH, "/api/states"),
    ] {
        let mut eos = Running::start(name, SHORT, false).await;
        let (sensors, asked, release) = Sensors::new(part);
        eos.connect(&sensors, "{}").await;
        let answer = tokio::spawn(send(eos.port, "GET", path, ""));
        tokio::time::timeout(LONG, asked).await.unwrap().unwrap();
        eos.put_values().await;
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        eos.ended().await;
        assert!(answer.await.unwrap().is_none());
        assert_eq!(eos.interval_on_disk(), 607.0);
        assert_eq!(eos.soc_on_disk(), 0.61);
        assert!(!eos.logged("did not end in time"));
        release.send(()).unwrap();
    }
}

/// Refuses new records in the database, like a full disk.
fn refuse_records(eos: &Running, refuse: bool) {
    use std::os::unix::ffi::OsStrExt;
    let path = eos.file("db/sqlitedatabase/data.db");
    let sql = if refuse {
        "CREATE TRIGGER refuse BEFORE INSERT ON records BEGIN SELECT RAISE(ABORT, 'full'); END"
    } else {
        "DROP TRIGGER refuse"
    };
    let mut db = eos_database::sqlite3::Connection::connect(path.as_os_str().as_bytes()).unwrap();
    db.execute(sql, &[]).unwrap();
    db.commit().unwrap();
}

#[tokio::test]
async fn a_failed_save_is_repeated_while_the_provider_still_hangs() {
    let eos = Running::start("save-again", LONG, true).await;
    eos.put_values().await;
    refuse_records(&eos, true);
    eos.block_file(true);
    let (release, client) = eos.hang_in(UPDATE).await;
    for _ in 0..2 {
        assert_eq!(eos.save_fails().await, [true; 2]);
        assert_eq!(eos.settings().await, [false, false]);
    }
    refuse_records(&eos, false);
    eos.block_file(false);
    // A panic during the write loses nothing either.
    let checkpoint = eos.owner.monitor.checkpoint.clone();
    checkpoint.during_next_write(|| panic!("a panic of the test"));
    let failed = eos.save_fails().await;
    assert_ne!(failed[0], failed[1]);
    assert_eq!(eos.save_fails().await, [false; 2]);
    assert_eq!(eos.interval_on_disk(), 607.0);
    assert_eq!(eos.stored(KEY).await, 0.61);
    // The owner knows that they are saved, and does not write them again.
    refuse_records(&eos, true);
    release.send(()).unwrap();
    assert_eq!(client.await.unwrap().unwrap().0, 200);
    let pending = eos
        .owner
        .call(|state| state.data.measurement.sequence.pending_writes())
        .await
        .unwrap();
    assert_eq!(pending, 0);
}

/// Never answers.
struct Silent(AtomicU32, std::sync::Mutex<std::sync::mpsc::Receiver<()>>);

impl Transport for Silent {
    fn send(
        &self,
        _: &mut eos_requests::Pools,
        _: &eos_requests::PreparedRequest,
        _: &eos_requests::Timeout,
    ) -> eos_requests::Result<eos_requests::Reply> {
        self.0.fetch_add(1, Ordering::Relaxed);
        let _ = self.1.lock().unwrap().recv();
        Err(eos_requests::Error::new(
            eos_requests::Class::ConnectionError,
            "offline",
        ))
    }
}

/// The threads of the server for blocking work, see `launch::main`.
const THREADS: usize = 40;

fn on_the_threads_of_the_server(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(THREADS)
        .build()
        .unwrap();
    runtime.block_on(test);
    runtime.shutdown_background();
}

#[test]
fn a_stop_saves_while_all_threads_for_blocking_work_wait() {
    on_the_threads_of_the_server(async {
        let mut eos = Running::start("no-thread", SHORT, false).await;
        eos.put_values().await;
        let (_release, _client) = eos.hang_in(UPDATE).await;
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        let busy = Arc::new(AtomicU32::new(0));
        for _ in 0..THREADS {
            let (wait, busy) = (wait.clone(), busy.clone());
            tokio::task::spawn_blocking(move || {
                busy.fetch_add(1, Ordering::Relaxed);
                let _ = wait.lock().unwrap().recv();
            });
        }
        eventually("the threads did not start", || {
            busy.load(Ordering::Relaxed) as usize == THREADS
        })
        .await;
        assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
        eos.ended().await;
        assert_eq!(eos.interval_on_disk(), 607.0);
        assert_eq!(eos.soc_on_disk(), 0.61);
        assert!(eos.file("cache/cachefilestore.json").is_file());
        drop(end);
    });
}

#[test]
fn few_requests_wait_for_home_assistant_at_the_same_time() {
    on_the_threads_of_the_server(async {
        let eos = Running::start("many-locations", SHORT, false).await;
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let silent = Arc::new(Silent(AtomicU32::new(0), std::sync::Mutex::new(wait)));
        let transport = silent.clone();
        eos.owner
            .call(move |state| {
                state.connections.transport = transport;
                state.supervisor_token = Some("test-only".into());
            })
            .await
            .unwrap();
        let clients: Vec<_> = (0..THREADS + 10)
            .map(|index| {
                let path = ["/v1/homeassistant/location", crate::home::PATH][index % 2];
                tokio::spawn(send(eos.port, "GET", path, ""))
            })
            .collect();
        eventually("no request was sent", || {
            silent.0.load(Ordering::Relaxed) == 6
        })
        .await;
        tokio::time::sleep(SHORT).await;
        // Four for the location, and two for the entities with places of their own.
        assert_eq!(silent.0.load(Ordering::Relaxed), 6);
        // The others follow.
        drop(end);
        for client in clients {
            assert_eq!(client.await.unwrap().unwrap().0, 502);
        }
    });
}

#[tokio::test]
async fn the_receipt_of_a_restart_waits_for_the_save_and_the_worker_ends() {
    const ID: &str = "restart-1";
    let mut eos = Running::start("restart-receipt", SHORT, false).await;
    eos.put_values().await;
    let (release, client) = eos.hang_in(UPDATE).await;
    let (entered, started) = oneshot::channel();
    let (go_on, wait) = oneshot::channel::<()>();
    let checkpoint = eos.owner.monitor.checkpoint.clone();
    checkpoint.during_next_write(move || {
        let _ = entered.send(());
        let _ = wait.blocking_recv();
    });
    drop(checkpoint);
    // The restart goes on without its client.
    let restart = tokio::spawn(send_as(eos.port, ID, "POST", RESTART, ""));
    tokio::time::timeout(LONG, started).await.unwrap().unwrap();
    restart.abort();
    let receipt = format!("/v1/operations/{ID}");
    assert_eq!(eos.send("GET", &receipt, "").await.1["state"], "running");
    assert_eq!(eos.settings().await, [false, true]);
    go_on.send(()).unwrap();
    let port = eos.port;
    tokio::time::timeout(LONG, async {
        while send(port, "GET", &receipt, "").await.unwrap().1["state"] != "completed" {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the receipt did not end");
    assert_eq!(eos.settings().await, [true, false]);
    assert_eq!(eos.interval_on_disk(), 607.0);
    release.send(()).unwrap();
    assert_eq!(client.await.unwrap().unwrap().0, 200);
    // It ends the pause.
    assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
    eos.ended().await;
    // No handle keeps the thread of the owner.
    let alive = Arc::new(());
    let ended = Arc::downgrade(&alive);
    eos.owner
        .call(move |state| {
            // The frozen clock of the tests keeps the jobs, which keep their owner.
            let clock = Arc::new(|| 0.0);
            let log = Arc::new(MemoryLog::default());
            let empty = eos_http::retention::RetentionManager::new(
                Arc::new(|_| Ok(eos_pydantic::value::Value::None)),
                eos_http::lifespan::SHUTDOWN_TIMEOUT,
                clock,
                log,
            );
            state.pins.as_ref().unwrap().set_retention_manager(empty);
            let keep = move |_: &mut eos_prediction::Update<'_, '_>| {
                let _ = &alive;
                Ok(())
            };
            state.data.prediction.set_updater("ElecPriceImport", keep)
        })
        .await
        .unwrap()
        .unwrap();
    let Running { owner, exit, .. } = eos;
    drop((owner, exit));
    eventually("the worker did not end", || ended.strong_count() == 0).await;
}

#[tokio::test]
async fn the_last_operation_saves_what_came_after_a_save_in_vain() {
    let limits = Limits {
        configuration: SHORT,
        measurements: SHORT,
        predictions: LONG,
        cache: LONG,
        restart: SHORT,
    };
    let mut eos = Running::start_with("late-owner", limits, false).await;
    eos.put_values().await;
    let (release, wait) = oneshot::channel::<()>();
    let owner = eos.owner.clone();
    let busy = tokio::spawn(async move { owner.call(move |_| wait.blocking_recv()).await });
    assert_eq!(eos.send("POST", SHUTDOWN, "").await.0, 200);
    eventually("the save waited longer", || {
        eos.logged("The save of the measurements did not end in time")
    })
    .await;
    release.send(()).unwrap();
    busy.await.unwrap().unwrap().unwrap();
    eos.ended().await;
    assert_eq!(eos.interval_on_disk(), 607.0);
    assert_eq!(eos.soc_on_disk(), 0.61);
}

/// An entity can change the token of Home Assistant for the next request of the same run.
#[tokio::test]
async fn the_log_hides_a_token_that_an_adapter_has_just_read() {
    let eos = Running::start("adapter-token", LONG, false).await;
    let api = "http://house.invalid/api/states";
    let transport = Arc::new(Fixtures::new(vec![
        Fixture::reply(
            "GET",
            &format!("{api}/sensor.token"),
            200,
            br#"{"state": "new-token-of-today"}"#,
        ),
        Fixture::reply(
            "GET",
            &format!("{api}/sensor.soc"),
            401,
            b"No access for new-token-of-today",
        ),
    ]));
    let settings = r#"{"adapter": {"provider": ["HomeAssistant"], "homeassistant": {
        "base_url": "http://house.invalid", "token": "test-only",
        "config_entity_ids": {"adapter/homeassistant/token": "sensor.token"},
        "device_measurement_entity_ids": {"bat1-soc-factor": "sensor.soc"}}}}"#;
    assert_eq!(eos.send("PUT", CONFIG, settings).await.0, 200);
    let used = transport.clone();
    let set = eos
        .owner
        .call(move |state| state.connections.transport = used);
    set.await.unwrap();
    eos.send("POST", RUN, "{}").await;
    assert_eq!(transport.outgoing().len(), 2);
    assert!(eos.logged("Failed to read sensor.soc: No access for ***"));
    assert!(!eos.logged("new-token"));
}
