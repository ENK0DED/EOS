//! Malformed, oversized and slow input: the work and the memory a client can make the
//! server spend, and the limits of `ServerConfig`.

mod common;

use eos_http::parse::{self, HeadScanner, Parsed};

/// The bytes the wire probes send (`parity/rest/wireanswers.json`).
fn probe_requests() -> Vec<Vec<u8>> {
    let document = common::json(&common::parity_rest().join("wireanswers.json"));
    document["probes"]
        .as_array()
        .unwrap_or_else(|| panic!("probes"))
        .iter()
        .map(|probe| {
            common::unzlib(&common::base64(
                probe["sent_zlib"].as_str().unwrap_or_default(),
            ))
        })
        .collect()
}

/// A small generator of the test (a linear congruential one, seeded).
struct Seeded(u64);

impl Seeded {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap_or(0) % bound.max(1)
    }
}

/// Feed `data` to a scanner one byte more per call, and compare each answer with
/// `parse_head` on the same prefix, up to the first complete or invalid one.
fn compare_on_prefixes(data: &[u8]) {
    let mut scanner = HeadScanner::default();
    for end in 1..=data.len() {
        let prefix = &data[..end];
        let scanned = scanner.scan(prefix);
        let parsed = parse::parse_head(prefix);
        assert_eq!(
            scanned,
            parsed,
            "prefix {:?}",
            String::from_utf8_lossy(prefix)
        );
        if parsed != Parsed::Incomplete {
            return;
        }
    }
}

#[test]
fn head_scanner_answers_as_parse_head_on_every_prefix() {
    const BYTES: &[u8] = b"\r\n \t:;/?#.0129AZaz~\x00\x7f\x80\xff";
    let mut seeded = Seeded(17);
    for request in probe_requests() {
        if request.len() > 4096 {
            continue;
        }
        compare_on_prefixes(&request);
        for _ in 0..20 {
            let mut mutated = request.clone();
            if mutated.is_empty() {
                break;
            }
            let at = seeded.below(mutated.len());
            mutated[at] = BYTES[seeded.below(BYTES.len())];
            compare_on_prefixes(&mutated);
        }
    }
}

#[test]
fn a_head_received_in_small_pieces_is_looked_at_once() {
    // 4 MiB of one field value, received 1 KiB at a time.
    let mut head = b"GET / HTTP/1.1\r\nHost: x\r\nX-Long: ".to_vec();
    head.resize(4 << 20, b'a');
    head.extend_from_slice(b"\r\n\r\n");
    let mut scanner = HeadScanner::default();
    let mut answer = Parsed::Incomplete;
    for end in (1024..head.len()).step_by(1024).chain([head.len()]) {
        answer = scanner.scan(&head[..end]);
        if answer != Parsed::Incomplete {
            break;
        }
    }
    assert!(
        matches!(answer, Parsed::Complete(_, used) if used == head.len()),
        "{answer:?}"
    );
    // Each byte once while scanning, once more in the final parse.
    assert!(
        scanner.examined() <= 2 * head.len() as u64,
        "{} bytes looked at for a head of {}",
        scanner.examined(),
        head.len()
    );
}

/// Feed `start`, then `fill` repeated in 1 KiB pieces up to 1 MiB, to a chunked body.
/// Returns the bytes fed when the body was refused; every piece before is used whole, so
/// the connection keeps none of it.
fn refused_after(start: &[u8], fill: u8) -> usize {
    let mut state = parse::BodyState::new(parse::Framing::Chunked);
    let mut out = Vec::new();
    let piece = [fill; 1024];
    let mut fed = 0;
    for data in std::iter::once(start).chain(std::iter::repeat_n(&piece[..], 1024)) {
        fed += data.len();
        match parse::read_body(&mut state, data, &mut out) {
            Some(used) => assert_eq!(used, data.len(), "a piece was kept"),
            None => return fed,
        }
    }
    panic!("1 MiB of {fill:?} after {start:?} was taken");
}

#[test]
fn chunk_lines_and_trailers_are_bounded() {
    // An extension of 1 MiB, a size of 1 MiB of zeros, 1 MiB of trailer fields: refused
    // within one piece after the bound.
    let line = parse::MAX_CHUNK_LINE + 1024 + 2;
    assert!(refused_after(b"5;", b'a') <= line);
    assert!(refused_after(b"", b'0') <= line);
    assert!(refused_after(b"0\r\nX-Trailer: ", b'a') <= parse::MAX_TRAILERS + 1024 + 3);
    // The server answers 400 and closes.
    let server = common::Server::start(false);
    let mut sent = b"POST /x HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n5;".to_vec();
    sent.resize(sent.len() + parse::MAX_CHUNK_LINE, b'a');
    sent.extend_from_slice(b"\r\n");
    let answer = server.exchange(&sent, std::time::Duration::from_secs(5));
    assert!(
        answer.starts_with(b"HTTP/1.1 400 Bad Request\r\n"),
        "{:?}",
        String::from_utf8_lossy(&answer)
    );
    assert!(
        answer.ends_with(b"<closed>"),
        "{:?}",
        String::from_utf8_lossy(&answer)
    );
}

/// The CPU time of a process in seconds (`utime` and `stime` of `/proc/<pid>/stat`, in
/// clock ticks of 1/100 s, Linux's `USER_HZ`).
fn cpu_seconds(pid: u32) -> f64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .unwrap_or_else(|error| panic!("{error}"));
    // The fields after the command name, which is in parentheses.
    let after = stat.rsplit_once(')').map_or("", |(_, after)| after);
    let fields: Vec<&str> = after.split_whitespace().collect();
    let ticks = |index: usize| -> f64 {
        fields
            .get(index)
            .and_then(|field| field.parse::<f64>().ok())
            .unwrap_or_else(|| panic!("stat {stat}"))
    };
    // `utime` and `stime` are fields 14 and 15; `after` starts with field 3.
    (ticks(11) + ticks(12)) / 100.0
}

#[test]
fn the_listener_rests_after_a_failed_accept() {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    if std::env::var_os("EOS_ROBUST_CHILD").is_some() {
        // The child: the server, until its standard input closes.
        let server = common::Server::start(false);
        println!("port {}", server.addr.port());
        let _ = std::io::stdout().flush();
        let mut rest = String::new();
        let _ = std::io::stdin().read_line(&mut rest);
        std::process::exit(0);
    }
    let exe = std::env::current_exe().unwrap_or_else(|error| panic!("{error}"));
    let mut child = Command::new("sh")
        .arg("-c")
        .arg("ulimit -n 64 && exec \"$0\" --exact the_listener_rests_after_a_failed_accept --nocapture --test-threads 1")
        .arg(exe)
        .env("EOS_ROBUST_CHILD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap_or_else(|error| panic!("{error}"));
    let stdout = child.stdout.take().unwrap_or_else(|| panic!("stdout"));
    let mut lines = std::io::BufReader::new(stdout).lines();
    let port: u16 = lines
        .by_ref()
        .map_while(Result::ok)
        .find_map(|line| {
            // The harness writes the name of the test before it on the same line.
            line.rsplit_once("port ")
                .and_then(|(_, port)| port.trim().parse().ok())
        })
        .unwrap_or_else(|| panic!("no port"));
    // More connections than the child has file descriptors: its accepts fail.
    let connections: Vec<_> = (0..100)
        .map(|_| std::net::TcpStream::connect(("127.0.0.1", port)))
        .collect();
    let before = cpu_seconds(child.id());
    std::thread::sleep(std::time::Duration::from_secs(2));
    let spent = cpu_seconds(child.id()) - before;
    drop(connections);
    let _ = child.kill();
    let _ = child.wait();
    // A spinning accept loop spends the 2 s; one accept per second a few milliseconds.
    assert!(spent < 0.5, "{spent} s of CPU in 2 s");
}

/// Send `data` on `stream` and read the bytes answered until `quiet` passes without one
/// (or the stream ends).
fn ask(stream: &mut std::net::TcpStream, data: &[u8], quiet: std::time::Duration) -> Vec<u8> {
    use std::io::{Read, Write};
    stream
        .set_read_timeout(Some(quiet))
        .unwrap_or_else(|e| panic!("{e}"));
    stream.write_all(data).unwrap_or_else(|e| panic!("{e}"));
    let mut answer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return answer,
            Ok(count) => answer.extend_from_slice(&chunk[..count]),
        }
    }
}

const GET: &[u8] = b"GET /nowhere HTTP/1.1\r\nHost: x\r\n\r\n";

#[test]
fn connections_beyond_the_limit_wait_in_the_backlog() {
    use std::time::Duration;
    let server = common::Server::start_config(eos_http::wire::ServerConfig {
        max_connections: Some(4),
        ..eos_http::wire::ServerConfig::default()
    });
    let connect = || std::net::TcpStream::connect(server.addr).unwrap_or_else(|e| panic!("{e}"));
    let mut served: Vec<_> = (0..4).map(|_| connect()).collect();
    for stream in &mut served {
        let answer = ask(stream, GET, Duration::from_millis(300));
        assert!(answer.starts_with(b"HTTP/1.1 404 "), "{answer:?}");
    }
    // The fifth is accepted by the kernel, not served while four are open.
    let mut fifth = connect();
    assert_eq!(ask(&mut fifth, GET, Duration::from_millis(500)), b"");
    drop(served.pop());
    let answer = ask(&mut fifth, b"", Duration::from_secs(3));
    assert!(answer.starts_with(b"HTTP/1.1 404 "), "{answer:?}");
}

/// Whether the server has closed `stream`: a read within `wait` ends the stream or fails
/// with a reset (the bytes sent after the close).
fn closed_within(stream: &mut std::net::TcpStream, wait: std::time::Duration) -> bool {
    use std::io::Read;
    stream
        .set_read_timeout(Some(wait))
        .unwrap_or_else(|e| panic!("{e}"));
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(error) => return error.kind() == std::io::ErrorKind::ConnectionReset,
        }
    }
}

#[test]
fn incomplete_requests_are_closed_after_their_time() {
    use std::io::Write;
    use std::time::Duration;
    let limit = Duration::from_millis(300);
    let server = common::Server::start_config(eos_http::wire::ServerConfig {
        head_timeout: Some(limit),
        body_idle_timeout: Some(limit),
        ..eos_http::wire::ServerConfig::default()
    });
    let connect = || std::net::TcpStream::connect(server.addr).unwrap_or_else(|e| panic!("{e}"));
    // A connection without a byte.
    let mut silent = connect();
    assert!(closed_within(&mut silent, Duration::from_secs(2)));
    // A head that goes on for longer than the limit, a line every 100 ms.
    let mut slow_head = connect();
    let _ = slow_head.write_all(b"GET /nowhere HTTP/1.1\r\n");
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(100));
        let _ = slow_head.write_all(b"X-More: a\r\n");
    }
    assert!(closed_within(&mut slow_head, Duration::from_millis(100)));
    // A body: a byte every 100 ms keeps the connection, silence closes it (the route does
    // not read the body; its answer is sent at once).
    let mut body = connect();
    let answer = ask(
        &mut body,
        b"POST /nowhere HTTP/1.1\r\nHost: x\r\nContent-Length: 100\r\n\r\n",
        Duration::from_millis(100),
    );
    assert!(answer.starts_with(b"HTTP/1.1 404 "), "{answer:?}");
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(100));
        body.write_all(b"a").unwrap_or_else(|e| panic!("{e}"));
    }
    assert!(!closed_within(&mut body, Duration::from_millis(100)));
    assert!(closed_within(&mut body, Duration::from_secs(2)));
    // Without the limits the reference's behaviour: open.
    let server = common::Server::start_config(eos_http::wire::ServerConfig {
        head_timeout: None,
        body_idle_timeout: None,
        ..eos_http::wire::ServerConfig::default()
    });
    let mut silent = std::net::TcpStream::connect(server.addr).unwrap_or_else(|e| panic!("{e}"));
    assert!(!closed_within(&mut silent, Duration::from_millis(800)));
}

#[test]
fn the_body_limit_applies_only_to_data_the_route_reads() {
    use eos_http::app::{App, Handler, Reply};
    use eos_http::wire::ServerConfig;
    use std::sync::Arc;
    use std::time::Duration;

    let start = |max_body| {
        let log = Arc::new(eos_http::log::MemoryLog::default());
        let mut app = App::new(log.clone());
        let echo = Handler::asynchronous(|request| async move {
            Ok(Reply::Response(eos_http::response::Response::new(
                200,
                request.body,
                None,
                &[],
            )))
        });
        app.push(
            App::api_route("POST", "/", "echo", echo)
                .unwrap()
                .with_body(),
        );
        common::Server::serve_with(
            app,
            log,
            ServerConfig {
                max_body,
                ..ServerConfig::default()
            },
        )
    };
    let server = start(Some(4));
    let send = |server: &common::Server, path: &str, data: &str| {
        let request = format!("POST {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n{data}");
        let reply = server.exchange(request.as_bytes(), Duration::from_secs(1));
        assert!(reply.ends_with(b"<closed>"), "{reply:?}");
        String::from_utf8(reply).unwrap()
    };
    let oversized = "Content-Length: 5\r\nExpect: 100-continue\r\n\r\n";
    for data in [
        oversized,
        "Transfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\n",
    ] {
        let answer = send(&server, "/", data);
        assert!(answer.starts_with("HTTP/1.1 413 "), "{answer}");
        assert!(answer.contains("connection: close\r\n"));
    }
    for data in [
        "Content-Length: 4\r\n\r\nabcd",
        "Transfer-Encoding: chunked\r\n\r\n2;more\r\nab\r\n2\r\ncd\r\n0\r\n\r\n",
    ] {
        assert!(send(&server, "/", data).ends_with("\r\n\r\nabcd<closed>"));
    }
    assert!(send(&server, "/missing", oversized).starts_with("HTTP/1.1 404 "));
    assert!(send(&start(None), "/", "Content-Length: 5\r\n\r\nabcde").ends_with("abcde<closed>"));
}

fn assert_bad_framing(fields_and_body: &str) {
    let server = common::Server::start(false);
    let request = format!("POST /x HTTP/1.1\r\nHost: x\r\n{fields_and_body}");
    let answer = server.exchange(request.as_bytes(), std::time::Duration::from_secs(1));
    assert!(
        answer.starts_with(b"HTTP/1.1 400 Bad Request\r\n"),
        "{answer:?}"
    );
    assert!(answer.ends_with(b"Invalid HTTP request received.<closed>"));
}

#[test]
fn chunked_may_appear_only_once_across_all_fields() {
    for coding in ["chunked, CHUNKED", "chunked\r\nTransfer-Encoding: chunked"] {
        assert_bad_framing(&format!("Transfer-Encoding: {coding}\r\n\r\n0\r\n\r\n"));
    }
}

#[test]
fn trailers_cannot_frame_a_message() {
    for field in ["Content-Length: 0", "tRaNsFeR-Encoding: chunked"] {
        assert_bad_framing(&format!(
            "Transfer-Encoding: chunked\r\n\r\n0\r\nX: y\r\n{field}\r\n\r\n"
        ));
        // Split every field name across reads.
        let mut state = parse::BodyState::new(parse::Framing::Chunked);
        let mut out = Vec::new();
        for byte in format!("0\r\n{field}").bytes().take_while(|&b| b != b':') {
            assert_eq!(parse::read_body(&mut state, &[byte], &mut out), Some(1));
        }
        assert_eq!(parse::read_body(&mut state, b":", &mut out), None);
    }
}

#[tokio::test]
async fn shutdown_drops_a_connection_blocked_on_a_write() {
    use eos_http::app::{App, Handler, Reply};
    use eos_http::wire::{ServerConfig, serve};
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpSocket;
    use tokio::time::{Instant, timeout};

    // Keep both socket queues small so a single reply cannot fit.
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_send_buffer_size(4096).unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let listener = socket.listen(1).unwrap();
    let addr = listener.local_addr().unwrap();
    let mut app = App::new(Arc::new(eos_http::log::MemoryLog::default()));
    const REPLY: usize = 256 << 10;
    let handler = Handler::asynchronous(|_| async {
        Ok(Reply::Response(eos_http::response::Response::new(
            200,
            vec![b'x'; REPLY],
            None,
            &[],
        )))
    });
    app.route("GET", "/nowhere", "large", handler).unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let limit = Duration::from_millis(50);
    let config = ServerConfig {
        shutdown_timeout: Some(limit),
        ..ServerConfig::default()
    };
    let server = tokio::spawn(serve(Arc::new(app), listener, config, async move {
        stopped.await.unwrap();
    }));
    let socket = TcpSocket::new_v4().unwrap();
    socket.set_recv_buffer_size(4096).unwrap();
    let mut client = socket.connect(addr).await.unwrap();
    client.write_all(GET).await.unwrap();
    // The connection is serving the request. Stop reading until serve returns.
    let wait = Duration::from_secs(2);
    assert_eq!(
        timeout(wait, client.read_u8()).await.unwrap().unwrap(),
        b'H'
    );
    let start = Instant::now();
    stop.send(()).unwrap();
    timeout(wait, server).await.unwrap().unwrap().unwrap();
    assert!(start.elapsed() >= limit);
    let mut rest = Vec::new();
    timeout(wait, client.read_to_end(&mut rest))
        .await
        .unwrap()
        .unwrap();
    assert!(rest.len() < REPLY);
}

fn pipelined_response(next: &str) -> String {
    use eos_http::app::{App, Handler, Reply};
    use eos_http::wire::ServerConfig;
    use std::{sync::Arc, time::Duration};

    let log = Arc::new(eos_http::log::MemoryLog::default());
    let mut app = App::new(log.clone());
    let reply = Handler::asynchronous(|_| async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        Ok(Reply::Response(eos_http::response::Response::new(
            200,
            b"first".to_vec(),
            None,
            &[],
        )))
    });
    app.push(
        App::api_route("POST", "/", "slow", reply)
            .unwrap()
            .with_body(),
    );
    let server = common::Server::serve_with(
        app,
        log,
        ServerConfig {
            head_timeout: Some(Duration::from_millis(120)),
            max_body: Some(4),
            ..ServerConfig::default()
        },
    );
    let requests = format!("POST / HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n{next}");
    String::from_utf8(server.exchange(requests.as_bytes(), Duration::from_secs(2))).unwrap()
}

#[test]
fn pipelined_refusal_follows_the_previous_answer() {
    for body in [
        "Content-Length: 5\r\n\r\n",
        "Transfer-Encoding: chunked\r\n\r\n5\r\n",
    ] {
        let reply = pipelined_response(&format!("POST / HTTP/1.1\r\nHost: x\r\n{body}"));
        assert!(reply.starts_with("HTTP/1.1 200 "), "{reply}");
        assert!(reply.contains("\r\n\r\nfirstHTTP/1.1 413 "), "{reply}");
        assert!(reply.ends_with("Content Too Large<closed>"), "{reply}");
    }
}

#[test]
fn pipelined_partial_head_expires_after_the_previous_answer() {
    let reply = pipelined_response("POST / HTTP/1.");
    assert!(reply.ends_with("\r\n\r\nfirst<closed>"), "{reply}");
}
