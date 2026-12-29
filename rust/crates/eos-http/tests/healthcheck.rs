//! Replays the golden cases of `parity/targets/healthcheck.py`: the container probe
//! against a small HTTP server that answers with the recorded status (as Python's
//! `http.server` writes it), and the publication of the port.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eos_http::healthcheck::{main, publish_port};
use eos_http::status;
use eos_parity::{Case, Error, Report, Value as Golden};
use num_bigint::BigInt;

/// A new empty folder below the target folder of the tests.
fn folder(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("healthcheck-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap_or_else(|error| panic!("{error}"));
    path
}

/// A server on 127.0.0.1 that answers one request with `status`; its port.
fn serve(status: u16) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("{error}"));
    let port = listener
        .local_addr()
        .unwrap_or_else(|error| panic!("{error}"))
        .port();
    (port, answer_one(listener, status))
}

fn answer_one(listener: TcpListener, status: u16) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                head.push(byte[0]);
            }
            let phrase = status::phrase(status).unwrap_or_default();
            let answer = format!(
                "HTTP/1.0 {status} {phrase}\r\nServer: BaseHTTP/0.6 Python/3.13.13\r\n\
                 Date: Thu, 01 Jan 2026 00:00:00 GMT\r\nContent-Length: 0\r\n\r\n"
            );
            let _ = stream.write_all(answer.as_bytes());
        }
    })
}

/// A server on `::` or `::1` has no listener for 127.0.0.1.
#[test]
fn a_server_on_ipv6_alone_is_healthy() {
    let Ok(listener) = TcpListener::bind("[::1]:0") else {
        return; // no IPv6 here
    };
    let port = listener.local_addr().unwrap().port();
    let server = answer_one(listener, 200);
    let path = folder("ipv6").join("port");
    std::fs::write(&path, port.to_string()).unwrap();
    let outcome = main(path.to_str());
    assert_eq!((outcome.status, outcome.stderr.as_str()), (0, ""));
    server.join().unwrap();
}

/// A port nothing listens on.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .unwrap_or_else(|error| panic!("{error}"))
}

fn text(value: &Golden) -> String {
    match value {
        Golden::Str(text) => text.clone(),
        other => panic!("not a str: {}", other.describe()),
    }
}

#[test]
fn probe() -> Result<(), Error> {
    let mut report = Report::new();
    for (number, call) in Case::load("http/healthcheck/main")?
        .calls
        .iter()
        .enumerate()
    {
        let dir = folder(&format!("probe-{number}"));
        let (port, server) = match call.arg("status")? {
            Golden::Int(code) => {
                let (port, thread) = serve(u16::try_from(*code).unwrap_or(500));
                (port, Some(thread))
            }
            _ => (free_port(), None),
        };
        let path = dir.join("port");
        if let Golden::Bytes(content) = call.arg("content")? {
            let filled = String::from_utf8_lossy(content).replace("{port}", &port.to_string());
            let bytes = if content.is_ascii() {
                filled.into_bytes()
            } else {
                content.clone()
            };
            std::fs::write(&path, bytes).unwrap_or_else(|error| panic!("{error}"));
        }
        let named = match text(call.arg("variable")?).as_str() {
            "unset" => None,
            "folder" => Some(dir.to_string_lossy().into_owned()),
            _ => Some(path.to_string_lossy().into_owned()),
        };
        let outcome = main(named.as_deref());
        if let Some(server) = server {
            let _ = server.join();
        }
        let _ = std::fs::remove_dir_all(&dir);
        report.add(call.compare_result(Golden::map([
            ("status", Golden::Int(i64::from(outcome.status))),
            (
                "stderr",
                Golden::Str(outcome.stderr.replace(&*dir.to_string_lossy(), "@DIR@")),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

/// A server on 127.0.0.1 answering its n-th connection with `answers[n]` (the last one
/// again) as `_scripted` of the recorder does; the request heads it received.
struct Scripted {
    port: u16,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<String>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Scripted {
    fn start(answers: Vec<Vec<u8>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|error| panic!("{error}"));
        let port = listener
            .local_addr()
            .unwrap_or_else(|error| panic!("{error}"))
            .port();
        let free = free_port().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (stopped, noted) = (Arc::clone(&stop), Arc::clone(&seen));
        let thread = std::thread::spawn(move || {
            let mut count = 0;
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut chunk = [0u8; 4096];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => head.extend_from_slice(&chunk[..read]),
                    }
                }
                let text: String = head.iter().map(|&byte| char::from(byte)).collect();
                noted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(text.replace(&port.to_string(), "{port}"));
                let answer = &answers[count.min(answers.len() - 1)];
                count += 1;
                let filled = replace(
                    &replace(answer, b"{port}", port.to_string().as_bytes()),
                    b"{free}",
                    free.as_bytes(),
                );
                let _ = stream.write_all(&filled);
            }
        });
        Self {
            port,
            stop,
            seen,
            thread: Some(thread),
        }
    }

    fn finish(mut self) -> Vec<String> {
        self.stop.store(true, Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// `bytes.replace(old, new)`.
fn replace(data: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at < data.len() {
        if data[at..].starts_with(old) {
            out.extend_from_slice(new);
            at += old.len();
        } else {
            out.push(data[at]);
            at += 1;
        }
    }
    out
}

#[test]
fn scripted_answers() -> Result<(), Error> {
    let mut report = Report::new();
    for (number, call) in Case::load("http/healthcheck/answers")?
        .calls
        .iter()
        .enumerate()
    {
        let Golden::List(script) = call.arg("script")? else {
            panic!("no script");
        };
        let answers: Vec<Vec<u8>> = script
            .iter()
            .map(|answer| match answer {
                Golden::Bytes(bytes) => bytes.clone(),
                other => panic!("not bytes: {}", other.describe()),
            })
            .collect();
        let server = Scripted::start(answers);
        let dir = folder(&format!("answers-{number}"));
        let path = dir.join("port");
        std::fs::write(&path, server.port.to_string()).unwrap_or_else(|error| panic!("{error}"));
        let outcome = main(Some(&path.to_string_lossy()));
        let requests = server.finish();
        let _ = std::fs::remove_dir_all(&dir);
        let requests = Golden::List(requests.into_iter().map(Golden::Str).collect());
        let uncaught = outcome
            .stderr
            .strip_prefix("EOS healthcheck failed: http.client.")
            .and_then(|rest| rest.split(':').next());
        let result = match uncaught {
            Some(class) => Golden::map([
                ("status", Golden::Int(i64::from(outcome.status))),
                ("uncaught", Golden::Str(class.to_owned())),
                ("requests", requests),
            ]),
            None => Golden::map([
                ("status", Golden::Int(i64::from(outcome.status))),
                ("stderr", Golden::Str(outcome.stderr)),
                ("requests", requests),
            ]),
        };
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

fn files(root: &Path, dir: &Path, found: &mut Vec<Golden>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(root, &path, found);
        } else {
            let relative = path
                .strip_prefix(root)
                .map(|part| part.to_string_lossy().into_owned())
                .unwrap_or_default();
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let mode = std::fs::metadata(&path)
                .map(|metadata| std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()))
                .unwrap_or_default();
            found.push(Golden::List(vec![
                Golden::Str(relative),
                Golden::Str(content),
                Golden::Str(format!("0o{:o}", mode & 0o777)),
            ]));
        }
    }
}

#[test]
fn publication() -> Result<(), Error> {
    let mut report = Report::new();
    for (number, call) in Case::load("http/healthcheck/publish_port")?
        .calls
        .iter()
        .enumerate()
    {
        let dir = folder(&format!("publish-{number}"));
        let port = match call.arg("port")? {
            Golden::Int(port) => BigInt::from(*port),
            other => panic!("not an int: {}", other.describe()),
        };
        let named = match call.arg("name")? {
            Golden::Str(name) => Some(dir.join(name).to_string_lossy().into_owned()),
            _ => None,
        };
        publish_port(&port, named.as_deref()).unwrap_or_else(|error| panic!("{error}"));
        let mut found = Vec::new();
        files(&dir, &dir, &mut found);
        found.sort_by_key(|entry| match entry {
            Golden::List(parts) => text(&parts[0]),
            _ => String::new(),
        });
        let _ = std::fs::remove_dir_all(&dir);
        report.add(call.compare_result(Golden::map([("files", Golden::List(found))])));
    }
    report.finish();
    Ok(())
}
