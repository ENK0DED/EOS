//! Helpers of the tests: the recorded files of `parity/rest` and a server in process.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use eos_http::eosredirect::{ServerSettings, SettingsSource};
use eos_http::log::{LogSink, MemoryLog};
use eos_http::wire::{self, ServerConfig};

/// `parity/rest` of the repository.
pub fn parity_rest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../parity/rest")
}

/// Bytes of base64 text.
pub fn base64(text: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .unwrap_or_else(|error| panic!("base64: {error}"))
}

/// Bytes of zlib data.
pub fn unzlib(data: &[u8]) -> Vec<u8> {
    miniz_oxide::inflate::decompress_to_vec_zlib(data)
        .unwrap_or_else(|error| panic!("zlib: {error:?}"))
}

/// The JSON of a file.
pub fn json(path: &PathBuf) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{path:?}: {error}"));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{path:?}: {error}"))
}

/// A body of a REST case (`format.decode_bytes`): `text` or `zlib`.
pub fn case_body(body: &serde_json::Value) -> Vec<u8> {
    if let Some(text) = body.get("text").and_then(serde_json::Value::as_str) {
        return text.as_bytes().to_vec();
    }
    if let Some(data) = body.get("zlib").and_then(serde_json::Value::as_str) {
        return unzlib(&base64(data));
    }
    panic!("unknown body {body}");
}

/// The parity application on a port of 127.0.0.1, on its own runtime thread.
pub struct Server {
    /// Where it listens.
    pub addr: SocketAddr,
    /// The lines it logged.
    pub log: Arc<MemoryLog>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    /// Start the stub application of `eos_http::parity` (control routes with `control`).
    pub fn start(control: bool) -> Self {
        Self::start_with(control.then(|| eos_http::parity::Pins::new(0)))
    }

    /// Start the stub application with the control routes on `pins`, if given.
    pub fn start_with(pins: Option<eos_http::parity::Pins>) -> Self {
        let log = Arc::new(MemoryLog::default());
        let host_ip: Arc<dyn Fn() -> String + Send + Sync> = Arc::new(|| "127.0.0.1".to_owned());
        let settings: SettingsSource =
            Arc::new(move || ServerSettings::defaults(Arc::clone(&host_ip)));
        let sink: Arc<dyn LogSink> = log.clone();
        let app = eos_http::parity::stub_app(&settings, pins.as_ref(), sink)
            .unwrap_or_else(|error| panic!("{error}"));
        Self::serve(app, log)
    }

    /// Serve `app`, which logs to `log`.
    pub fn serve(app: eos_http::app::App, log: Arc<MemoryLog>) -> Self {
        let app = Arc::new(app);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        listener
            .set_nonblocking(true)
            .unwrap_or_else(|e| panic!("{e}"));
        let addr = listener.local_addr().unwrap_or_else(|e| panic!("{e}"));
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .max_blocking_threads(40)
                .build()
                .unwrap_or_else(|e| panic!("{e}"));
            runtime.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).unwrap_or_else(|e| panic!("{e}"));
                let shutdown = async move {
                    let _ = stopped.await;
                };
                let _ = wire::serve(app, listener, ServerConfig::default(), shutdown).await;
            });
        });
        Self {
            addr,
            log,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// Send `data` on a new connection; the bytes answered until close or `quiet`.
    pub fn exchange(&self, data: &[u8], quiet: Duration) -> Vec<u8> {
        exchange(self.addr, data, quiet)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `exchange` of `parity/rest/wire.py`.
pub fn exchange(addr: SocketAddr, data: &[u8], quiet: Duration) -> Vec<u8> {
    let mut answer = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut stream = TcpStream::connect(addr).unwrap_or_else(|e| panic!("{e}"));
    stream
        .set_read_timeout(Some(quiet))
        .unwrap_or_else(|e| panic!("{e}"));
    if !data.is_empty() {
        stream.write_all(data).unwrap_or_else(|e| panic!("{e}"));
    }
    let mut chunk = vec![0u8; 65_536];
    while Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) => {
                answer.extend_from_slice(b"<closed>");
                break;
            }
            Ok(count) => answer.extend_from_slice(&chunk[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {
                answer.extend_from_slice(b"<reset>");
                break;
            }
            Err(error) => panic!("{error}"),
        }
    }
    answer
}

/// `normalized` of `parity/rest/wire.py`: `date` and `server` lines blanked (at the start
/// of any line, names in any case), `:<port>/` written `:{port}/`.
pub fn normalized(answer: &[u8], port: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(answer.len());
    let mut at = 0;
    while at < answer.len() {
        let line_start = at == 0 || answer[at - 1] == b'\n';
        if line_start {
            let rest = &answer[at..];
            let name = ["date", "server"].into_iter().find(|name| {
                rest.len() > name.len() + 1
                    && rest[..name.len()].eq_ignore_ascii_case(name.as_bytes())
                    && &rest[name.len()..name.len() + 2] == b": "
            });
            if let Some(name) = name {
                let line_end = rest
                    .windows(2)
                    .position(|pair| pair == b"\r\n")
                    .filter(|end| !rest[..*end].contains(&b'\n'));
                if let Some(end) = line_end {
                    out.extend_from_slice(name.as_bytes());
                    out.extend_from_slice(b": *\r\n");
                    at += end + 2;
                    continue;
                }
            }
        }
        out.push(answer[at]);
        at += 1;
    }
    let from = format!(":{port}/").into_bytes();
    let mut replaced = Vec::with_capacity(out.len());
    let mut index = 0;
    while index < out.len() {
        if out[index..].starts_with(&from) {
            replaced.extend_from_slice(b":{port}/");
            index += from.len();
        } else {
            replaced.push(out[index]);
            index += 1;
        }
    }
    replaced
}
