//! Production command line and the separate local-only fixture process.
use crate::{
    lifecycle::{self, Exit, Settings},
    mdns,
    runtime::Application,
    startup, watchdog,
    worker::Worker,
};
use eos_http::{
    app::App,
    cli::{self, CliArgs, Terminal},
    eosredirect::SettingsSource,
    healthcheck,
    lifespan::{self, Lifespan},
    log::{Level, LogRecord, LogSink},
    parity::{self, Pins, SetUp},
    retention::MonotonicClock,
    wire::{self, ServerConfig},
};
use eos_logging::Logger;
use std::{
    env, io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::process::CommandExt,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpSocket},
    sync::watch,
};

/// The seconds that a stop of the fixture process may take, for tests of the limit.
const ENV_STOP_SECONDS: &str = "EOS_PARITY_STOP_SECONDS";
/// The same for a restart.
const ENV_RESTART_SECONDS: &str = "EOS_PARITY_RESTART_SECONDS";

fn fail(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// Run an EOS server process. Only the dedicated parity executable enables
/// frozen time, loopback-only traffic and optional fixture control routes.
pub fn main(offline: bool) -> i32 {
    let mut args = env::args_os();
    let name = args
        .next()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let Ok(args) = args
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("{name}: error: expected UTF-8 command-line arguments");
        return 2;
    };
    if !offline && args == ["--healthcheck"] {
        let outcome = healthcheck::main(env::var(healthcheck::PORT_FILE_ENV).ok().as_deref());
        eprint!("{}", outcome.stderr);
        return outcome.status;
    }
    let (parsed, unknown) = match cli::cli_parse_args(&name, &args, &Terminal::of_process()) {
        Err(exit) => {
            print!("{}", exit.stdout);
            eprint!("{}", exit.stderr);
            return exit.status;
        }
        Ok(parsed) => parsed,
    };
    if let Err(error) = watchdog::hold_terminate() {
        eprintln!("Wattwerk: {error}");
        return 1;
    }
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(40)
        .build()
        .and_then(|runtime| {
            let result = runtime.block_on(serve(parsed, unknown, offline));
            // The state is saved. Do not wait for a slow lookup or download.
            runtime.shutdown_background();
            result
        });
    match result {
        Ok(Exit::Stop) => {
            watchdog::raise_again();
            0
        }
        // uvicorn raises SIGINT again as well, but `uvicorn.run` catches it.
        Ok(Exit::Interrupt) => 0,
        Ok(Exit::Restart { data, config }) if !offline => {
            // Replace the process after the listener and stores are closed. This
            // also works when the server is PID 1 in an application container.
            let error = env::current_exe().and_then(|exe| {
                let mut command = Command::new(exe);
                command.args(args);
                if let Some(path) = data {
                    command.env("EOS_DIR", path);
                }
                if let Some(path) = config {
                    command.env("EOS_CONFIG_DIR", path);
                }
                Err::<(), _>(command.exec())
            });
            if let Err(e) = error {
                eprintln!("Wattwerk restart failed: {e}");
            }
            1
        }
        Ok(Exit::Restart { .. }) => 0,
        Err(e) => {
            eprintln!("Wattwerk: {e}");
            1
        }
    }
}

async fn serve(args: CliArgs, unknown: Vec<String>, offline: bool) -> io::Result<Exit> {
    let seconds = |name, default| {
        let seconds = env::var(name).ok().filter(|_| offline);
        let seconds = seconds.and_then(|seconds| seconds.parse().ok());
        seconds.map_or(default, Duration::from_secs)
    };
    let defaults = watchdog::Limits::default();
    let limits = watchdog::Limits {
        stop: seconds(ENV_STOP_SECONDS, defaults.stop),
        restart: seconds(ENV_RESTART_SECONDS, defaults.restart),
    };
    let (stop, stopping) = watch::channel(None);
    let ending = watch::Sender::new(false);
    let mut forced = watchdog::start(stop.clone(), ending.clone(), limits)?;
    let setup = if offline {
        Some(
            SetUp::from_vars(|key| env::var(key).ok())
                .map_err(fail)?
                .ok_or_else(|| fail("The fixture server requires EOS_PARITY_NOW"))?,
        )
    } else {
        None
    };
    let pins = setup.as_ref().map(|s| Pins::new(s.now_us));
    let port_override = if offline {
        Some(
            args.port
                .as_ref()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or_else(|| fail("Expected --port"))?,
        )
    } else {
        None
    };
    let inputs = if offline {
        let (empty, _) = cli::cli_parse_args("wattwerk", &[], &Terminal::of_process())
            .map_err(|e| fail(e.stderr))?;
        startup::inputs(empty)?
    } else {
        startup::inputs(args)?
    };
    let (publish, settings) = watch::channel(Settings::initial());
    let log = Arc::new(Logger::new(env::var("EOS_LOGGING__LEVEL").ok()));
    eos_log::install(log.clone());
    let init_log = log.clone();
    let frozen = pins.clone();
    let owner = Worker::start_inner(
        move || {
            let context = frozen.as_ref().map(Pins::context).unwrap_or_default();
            eos_time::context::with_context(context, || {
                Application::open(inputs, frozen, init_log, publish, stop)
            })
        },
        offline,
    )
    .await?;
    if !unknown.is_empty() {
        log.log(LogRecord::loguru(
            Level::Warning,
            &format!(
                "Unknown command line arguments ignored: {}",
                unknown.join(" ")
            ),
        ));
    }
    let initial = settings.borrow().clone();
    let host = if offline {
        "127.0.0.1".into()
    } else {
        initial
            .server
            .host
            .ok_or_else(|| fail("Expected server.host"))?
    };
    let port = port_override
        .or_else(|| initial.port.and_then(|v| u16::try_from(v).ok()))
        .ok_or_else(|| fail("Invalid server.port"))?;
    let life = lifecycle::lifespan(&owner, settings.clone(), log.clone());
    let redirects: SettingsSource = Arc::new(move || settings.borrow().server.clone());
    let web = if offline { None } else { startup::web_root() };
    owner
        .monitor
        .set("dashboard", serde_json::json!(web.is_some()));
    let mut dashboard = web.is_some();
    let mut app = match owner.app(log.clone(), &redirects, web.as_deref()) {
        Err(_) if dashboard => {
            dashboard = false;
            owner.monitor.set("dashboard", serde_json::json!(false));
            log.event(
                Level::Error,
                "Wattwerk dashboard unavailable. Starting API only.",
            );
            owner.app(log.clone(), &redirects, None)?
        }
        result => result?,
    };
    if let Some(pins) = &pins
        && setup.is_some_and(|s| s.control)
    {
        app.insert_front(parity::control_routes(pins).map_err(|e| fail(e.0))?);
    }
    // Linux uptime includes time asleep. Each job runs at most once on
    // resumption and is rescheduled from completion, without replaying slots.
    let origin = Instant::now();
    let offset = std::sync::Mutex::new(0.0);
    let clock = Arc::new(move || {
        let mut baseline = offset
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let uptime = std::fs::read_to_string("/proc/uptime").unwrap_or_default();
        elapsed_seconds(
            &mut baseline,
            origin.elapsed().as_secs_f64(),
            initial_seconds(&uptime),
        )
    });
    let announce = initial.mdns.map(|mut settings| {
        // The dashboard has no port of its own.
        settings.eosdash_port = dashboard.then_some(settings.port);
        settings
    });
    let server = Server {
        owner,
        life,
        clock,
        log,
        pins,
        stopping: stopping.clone(),
        ending,
        announce,
    };
    let running = server.run(app, async {
        let (listeners, bound_port) = bind_host(&host, port).await?;
        if !offline {
            healthcheck::publish_port(
                &bound_port.into(),
                env::var(healthcheck::PORT_FILE_ENV).ok().as_deref(),
            )?;
        }
        let config = ServerConfig {
            access_log: !offline,
            ..Default::default()
        };
        Ok((listeners, config))
    });
    tokio::select! {
        result = running => result?,
        _ = forced.wait_for(|forced| *forced) => return Err(fail("Shutdown interrupted")),
    }
    // Read last: a stop signal during the shutdown cancels a restart.
    Ok(stopping.borrow().clone().unwrap_or(Exit::Stop))
}

/// The server from its startup to the last save.
pub(crate) struct Server {
    pub(crate) owner: Worker<Application>,
    pub(crate) life: Lifespan,
    pub(crate) clock: MonotonicClock,
    pub(crate) log: Arc<Logger>,
    pub(crate) pins: Option<Pins>,
    pub(crate) stopping: watch::Receiver<Option<Exit>>,
    /// Set when the server begins to end.
    pub(crate) ending: watch::Sender<bool>,
    /// The announcement on the local network, if this process makes one.
    pub(crate) announce: Option<eos_mdns::Settings>,
}

impl Server {
    /// Answers requests until a stop is requested or the pause of a restart is over, then
    /// ends the connections, the background jobs and saves the state. The limits of these
    /// steps are in [`crate::lifecycle`].
    pub(crate) async fn run(
        mut self,
        app: App,
        listen: impl Future<Output = io::Result<(Vec<TcpListener>, ServerConfig)>>,
    ) -> io::Result<()> {
        let started = lifespan::startup(&self.life, self.clock, self.log, self.pins.as_ref())
            .await
            .map_err(|e| fail(e.str()))?;
        // Announce the server in the background. A failure is only logged.
        let announcement = self.announce.and_then(mdns::start::<eos_mdns::Sockets>);
        let scheduler = Arc::new(started.manager.clone());
        let monitor = &self.owner.monitor;
        monitor.scheduler(&scheduler);
        let result = async {
            let (listeners, config) = listen.await?;
            let loopback = listeners.iter().any(accepts_probe);
            monitor.set("probe_bound", serde_json::json!(loopback));
            wire::serve_listeners(Arc::new(app), listeners, config, async {
                tokio::select! {
                    _ = self.stopping.wait_for(|exit| exit.as_ref().is_some_and(Exit::is_stop)) => {}
                    () = monitor.restart_due() => {}
                }
                self.ending.send_replace(true);
            })
            .await
        }
        .await;
        monitor.stop();
        // Withdraw it while the background jobs end, so that no client finds a server that
        // stops. It takes a second at most.
        let withdrawal = async {
            if let Some(announcement) = announcement {
                announcement.stop().await;
            }
        };
        let (ended, ()) = tokio::join!(lifespan::shutdown(started, &self.life), withdrawal);
        ended.map_err(|e| fail(e.str()))?;
        result
    }
}

// The packaged probe asks 127.0.0.1 and then ::1.
fn accepts_probe(listener: &TcpListener) -> bool {
    listener.local_addr().is_ok_and(|addr| {
        let ip = addr.ip();
        ip.is_unspecified() || ip == Ipv4Addr::LOCALHOST || ip == Ipv6Addr::LOCALHOST
    })
}

#[tokio::test]
async fn an_ipv6_listener_accepts_ipv6_only_and_the_probe() {
    // A system without IPv6 has nothing to check.
    if std::net::TcpListener::bind("[::1]:0").is_err() {
        return;
    }
    for host in ["::1", "::"] {
        let (listeners, port) = bind_host(host, 0).await.unwrap();
        assert_eq!(listeners.len(), 1);
        assert!(socket2::SockRef::from(&listeners[0]).only_v6().unwrap());
        assert!(accepts_probe(&listeners[0]));
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        std::net::TcpStream::connect(("::1", port)).unwrap();
    }
}

/// Like `TcpListener::bind`, but an IPv6 address accepts IPv6 connections only, as in uvicorn.
fn listen_on(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = if addr.is_ipv6() {
        let socket = TcpSocket::new_v6()?;
        socket2::SockRef::from(&socket).set_only_v6(true)?;
        socket
    } else {
        TcpSocket::new_v4()?
    };
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(1024)
}

async fn bind_host(host: &str, mut port: u16) -> io::Result<(Vec<TcpListener>, u16)> {
    let mut listeners = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for mut addr in tokio::net::lookup_host((host, port)).await? {
        addr.set_port(port);
        if !seen.insert(addr) {
            continue;
        }
        let listener = match listen_on(addr) {
            Ok(listener) => listener,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        };
        port = listener.local_addr()?.port();
        listeners.push(listener);
    }
    if listeners.is_empty() {
        return Err(fail("No local address available for server.host"));
    }
    Ok((listeners, port))
}

#[tokio::test]
async fn localhost_accepts_the_ipv4_health_probe_and_resolved_loopbacks() {
    let (listeners, port) = bind_host("localhost", 0).await.unwrap();
    let mut addresses = vec![std::net::SocketAddr::from(([127, 0, 0, 1], port))];
    for listener in &listeners {
        addresses.push(listener.local_addr().unwrap());
    }
    for addr in addresses {
        tokio::net::TcpStream::connect(addr).await.unwrap();
    }
}

pub(crate) fn check_account(user: &str) -> io::Result<()> {
    let current = Command::new("/usr/bin/id").arg("-un").output()?;
    if current.status.success() && String::from_utf8_lossy(&current.stdout).trim() == user {
        return Ok(());
    }
    Err(fail(
        "Start Wattwerk under the configured server.run_as_user account",
    ))
}

fn elapsed_seconds(offset: &mut f64, elapsed: f64, uptime: f64) -> f64 {
    if uptime > *offset + elapsed {
        *offset = uptime - elapsed;
    }
    *offset + elapsed
}

#[test]
fn suspend_advances_due_times_even_if_the_next_probe_fails() {
    let mut offset = 0.;
    assert_eq!(elapsed_seconds(&mut offset, 0., 10.), 10.);
    assert_eq!(elapsed_seconds(&mut offset, 2., 3612.), 3612.);
    assert_eq!(elapsed_seconds(&mut offset, 3., 0.), 3613.);
}

fn initial_seconds(uptime: &str) -> f64 {
    uptime
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or_default()
}

#[test]
fn first_tick_uses_system_uptime_and_ignores_idle_seconds() {
    assert_eq!(initial_seconds("7.50 342.01\n"), 7.5);
    assert_eq!(initial_seconds(""), 0.0);
    assert_eq!(initial_seconds("NaN"), 0.0);
}
