//! Production command line and the separate local-only fixture process.
use crate::{
    lifecycle::{self, Exit, Settings},
    mdns,
    runtime::Application,
    startup,
    worker::Worker,
};
use eos_http::{
    app::App,
    cli::{self, CliArgs, Terminal},
    eosredirect::SettingsSource,
    healthcheck,
    lifespan::{self, Lifespan},
    log::Level,
    parity::{self, Pins, SetUp},
    retention::MonotonicClock,
    wire::{self, ServerConfig},
};
use eos_logging::Logger;
use std::{
    env, io,
    os::unix::process::CommandExt,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use tokio::{
    net::TcpListener,
    signal::unix::{SignalKind, signal},
    sync::watch,
};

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
        Ok(Exit::Stop) => 0,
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
    let (stop, stopping) = watch::channel(None);
    let ending = Arc::new(AtomicBool::new(false));
    let mut forced = watch_signals(stop.clone(), ending.clone())?;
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
        // Without their text, which can be anything.
        log.event(Level::Warning, "Unknown command line arguments ignored.");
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
    pub(crate) ending: Arc<AtomicBool>,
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
        let log = self.log.clone();
        let started = lifespan::startup(&self.life, self.clock, self.log, self.pins.as_ref())
            .await
            .map_err(|e| fail(e.str()))?;
        // Announce the server in the background. A failure is only logged.
        let announcement = self
            .announce
            .and_then(|settings| mdns::start::<eos_mdns::Sockets>(settings, log));
        let scheduler = Arc::new(started.manager.clone());
        let monitor = &self.owner.monitor;
        monitor.scheduler(&scheduler);
        let result = async {
            let (listeners, config) = listen.await?;
            let loopback = listeners.iter().any(accepts_probe);
            monitor.set("probe_bound", serde_json::json!(loopback));
            wire::serve_listeners(Arc::new(app), listeners, config, async {
                tokio::select! {
                    _ = self.stopping.wait_for(|exit| *exit == Some(Exit::Stop)) => {}
                    () = monitor.restart_due() => {}
                }
                self.ending.store(true, Ordering::Relaxed);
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

/// uvicorn's `handle_exit` for the whole life of the process: SIGTERM and SIGINT stop the
/// server, also instead of a requested restart (`cancel_restart_on_stop`). SIGINT while it
/// stops ends it without waiting. As the first process of a container (PID 1) Linux would
/// ignore a signal without a handler, also during the start.
fn watch_signals(
    stop: watch::Sender<Option<Exit>>,
    ending: Arc<AtomicBool>,
) -> io::Result<watch::Receiver<bool>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let (force, forced) = watch::channel(false);
    tokio::spawn(async move {
        loop {
            let interrupted = tokio::select! {
                _ = terminate.recv() => false,
                _ = interrupt.recv() => true,
            };
            let stopping = ending.load(Ordering::Relaxed) || *stop.borrow() == Some(Exit::Stop);
            if interrupted && stopping {
                force.send_replace(true);
            }
            stop.send_replace(Some(Exit::Stop));
        }
    });
    Ok(forced)
}

// The packaged probe always uses 127.0.0.1. A wildcard IPv6 listener
// receives it only when the operating system enabled dual-stack service.
fn accepts_probe(listener: &TcpListener) -> bool {
    use std::net::{IpAddr, Ipv4Addr};
    match listener.local_addr().map(|addr| addr.ip()) {
        Ok(IpAddr::V4(ip)) => ip.is_unspecified() || ip == Ipv4Addr::LOCALHOST,
        Ok(IpAddr::V6(ip)) => {
            (ip.is_unspecified() || ip.to_ipv4_mapped() == Some(Ipv4Addr::LOCALHOST))
                && matches!(socket2::SockRef::from(listener).only_v6(), Ok(false))
        }
        Err(_) => false,
    }
}

#[tokio::test]
async fn probe_readiness_matches_dual_stack_listeners() {
    for only_v6 in [true, false] {
        let Ok(socket) = tokio::net::TcpSocket::new_v6() else {
            return;
        };
        socket2::SockRef::from(&socket)
            .set_only_v6(only_v6)
            .unwrap();
        socket.bind("[::]:0".parse().unwrap()).unwrap();
        assert_eq!(accepts_probe(&socket.listen(1).unwrap()), !only_v6);
    }
}

async fn bind_host(host: &str, mut port: u16) -> io::Result<(Vec<TcpListener>, u16)> {
    let mut listeners = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for mut addr in tokio::net::lookup_host((host, port)).await? {
        addr.set_port(port);
        if !seen.insert(addr) {
            continue;
        }
        let listener = match TcpListener::bind(addr).await {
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
