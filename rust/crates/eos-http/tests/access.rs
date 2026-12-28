//! Replays the golden case of `parity/targets/httpaccess.py`: uvicorn's access line for
//! the answers of a small application (`GET /ok` answers, `GET /boom` raises,
//! `GET /header` answers 200 if `X-Probe` is `a b`), sent on
//! one connection to the server in process.

mod common;

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eos_http::app::{App, Handler, Reply};
use eos_http::log::{Level, MemoryLog};
use eos_http::problem::Raised;
use eos_http::response::Response;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::{Dict, Value};

fn application(log: Arc<MemoryLog>) -> App {
    let mut app = App::new(log);
    app.route(
        "GET",
        "/ok",
        "ok",
        Handler::asynchronous(|_request| async {
            Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![(
                "ok".to_owned(),
                Value::from(1_i64),
            )]))))
        }),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    app.route(
        "GET",
        "/boom",
        "boom",
        Handler::asynchronous(|_request| async { Err(Raised::other("RuntimeError", "boom")) }),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    app.route(
        "GET",
        "/header",
        "header",
        Handler::asynchronous(|request| async move {
            let expected = request.header("x-probe").as_deref() == Some("a b");
            let status = if expected { 200 } else { 417 };
            Ok(Reply::Response(Response::new(
                status,
                Vec::new(),
                None,
                &[],
            )))
        }),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    app
}

/// Send `raw` on one connection; the answer and the port of the client.
fn send(port: u16, raw: &[u8]) -> (Vec<u8>, u16) {
    let mut stream =
        std::net::TcpStream::connect(("127.0.0.1", port)).unwrap_or_else(|e| panic!("{e}"));
    let client = stream.local_addr().unwrap_or_else(|e| panic!("{e}")).port();
    stream
        .set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap_or_else(|e| panic!("{e}"));
    stream.write_all(raw).unwrap_or_else(|e| panic!("{e}"));
    let mut answer = Vec::new();
    let mut chunk = [0u8; 65_536];
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(count) => answer.extend_from_slice(&chunk[..count]),
        }
    }
    (answer, client)
}

#[test]
fn access_lines() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("http/access/access")?.calls {
        let Golden::Bytes(raw) = call.arg("raw")? else {
            panic!("raw is no bytes");
        };
        let log = Arc::new(MemoryLog::default());
        let server = common::Server::serve(application(Arc::clone(&log)), Arc::clone(&log));
        let (answer, client) = send(server.addr.port(), raw);
        drop(server);
        let lines: Vec<Golden> = log
            .take()
            .into_iter()
            .filter(|record| record.logger == "uvicorn.access")
            .map(|record| {
                let level = match record.level {
                    Level::Info => "INFO",
                    _ => "OTHER",
                };
                Golden::List(vec![
                    Golden::Str(level.to_owned()),
                    Golden::Str(record.message.replace(&format!(":{client} "), ":{client} ")),
                ])
            })
            .collect();
        let status: Vec<Golden> = answer
            .split(|&byte| byte == b'\n')
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
            .filter(|line| {
                line.starts_with(b"HTTP/1.1 ")
                    && line.len() >= 12
                    && line[9..12].iter().all(u8::is_ascii_digit)
            })
            .map(|line| Golden::Str(line.iter().map(|&byte| char::from(byte)).collect()))
            .collect();
        report.add(call.compare_result(Golden::map([
            ("lines", Golden::List(lines)),
            ("status", Golden::List(status)),
        ])));
    }
    report.finish();
    Ok(())
}
