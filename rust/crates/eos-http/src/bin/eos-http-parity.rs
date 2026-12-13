//! The HTTP layer alone on a port, for the REST cases and the wire probes: the
//! documentation routes, the operations of the reference as stubs (500 problem document),
//! `/site-map` and the catch-all routes, and with `EOS_PARITY_CONTROL=1` the control
//! routes in front of them.
//!
//! Usage: `eos-http-parity --port <port> [--host <address>]` with the variables of the
//! set-up contract (`parity/README.md`, "REST cases"). With `EOS_PARITY_NOW` set the
//! host address is `127.0.0.1`, as the pinned reference finds it without a network, and
//! `EOS_DIR`, `EOS_CONFIG_DIR` and the instant must be valid (else exit status 2).

use std::process::ExitCode;
use std::sync::Arc;

use eos_http::eosredirect::{self, ServerSettings, SettingsSource};
use eos_http::log::StderrLog;
use eos_http::parity::{Pins, SetUp};
use eos_http::wire::{self, ServerConfig};

/// anyio's default thread limiter: 40 threads for `run_in_threadpool`.
const THREADPOOL_SIZE: usize = 40;

fn usage(message: &str) -> ExitCode {
    eprintln!(
        "usage: eos-http-parity --port PORT [--host HOST]\neos-http-parity: error: {message}"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut host = "127.0.0.1".to_owned();
    let mut port: Option<u16> = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--host" => match arguments.next() {
                Some(value) => host = value,
                None => return usage("argument --host: expected one argument"),
            },
            "--port" => match arguments.next().and_then(|value| value.parse().ok()) {
                Some(value) => port = Some(value),
                None => return usage("argument --port: expected a port"),
            },
            other => return usage(&format!("unrecognized arguments: {other}")),
        }
    }
    let Some(port) = port else {
        return usage("the following arguments are required: --port");
    };
    let set_up = match SetUp::from_vars(|name| std::env::var(name).ok()) {
        Ok(set_up) => set_up,
        Err(error) => return usage(&error.0),
    };
    let pinned = set_up.is_some();
    let host_ip: Arc<dyn Fn() -> String + Send + Sync> = if pinned {
        Arc::new(|| "127.0.0.1".to_owned())
    } else {
        Arc::new(eosredirect::get_host_ip)
    };
    let settings: SettingsSource = Arc::new(move || ServerSettings::defaults(Arc::clone(&host_ip)));
    let pins = set_up
        .as_ref()
        .filter(|set_up| set_up.control)
        .map(|set_up| Pins::new(set_up.now_us));
    let app = match eos_http::parity::stub_app(&settings, pins.as_ref(), Arc::new(StderrLog)) {
        Ok(app) => Arc::new(app),
        Err(error) => {
            eprintln!("eos-http-parity: {}", error.0);
            return ExitCode::from(1);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(THREADPOOL_SIZE)
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("eos-http-parity: {error}");
            return ExitCode::from(1);
        }
    };
    let served = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await?;
        wire::serve(
            app,
            listener,
            // `parity/rest/serve.py` runs uvicorn with `access_log=False`.
            ServerConfig {
                access_log: false,
                ..ServerConfig::default()
            },
            wire::shutdown_signal(),
        )
        .await
    });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("eos-http-parity: {error}");
            ExitCode::from(1)
        }
    }
}
