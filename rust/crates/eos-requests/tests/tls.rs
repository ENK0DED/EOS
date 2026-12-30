//! https through the network transport, against a TLS server of the test on 127.0.0.1
//! with certificates made here (rcgen): a request as a provider sends it, the reuse of a
//! TLS connection, and the failures a caller sees as `SSLError` (a `ConnectionError`) or
//! `ReadTimeout`. No golden: the texts of TLS failures are the port's own, and the
//! reference cannot be pointed at these roots without changing it.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use eos_requests::{Arguments, Class, Error, Network, Params, Seconds, Timeout, Transport};
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// A root and the settings of a server whose certificate it signed for `names`.
struct Pki {
    root: Vec<u8>,
    server: Arc<ServerConfig>,
}

fn pki(names: &[&str]) -> Pki {
    let root_key = KeyPair::generate().expect("a key");
    let mut root_params = CertificateParams::new(Vec::<String>::new()).expect("parameters");
    root_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = CertifiedIssuer::self_signed(root_params, root_key).expect("a root");
    let leaf_key = KeyPair::generate().expect("a key");
    let names: Vec<String> = names.iter().map(|&n| n.to_owned()).collect();
    let leaf = CertificateParams::new(names)
        .expect("parameters")
        .signed_by(&leaf_key, &root)
        .expect("a certificate");
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone()], key)
        .expect("server settings");
    Pki {
        root: root.der().to_vec(),
        server: Arc::new(server),
    }
}

/// What the server read: per request the connection number and the head.
type Seen = Vec<(usize, String)>;

/// A TLS server that answers the requests of up to `connections` connections with
/// `answers` in order.
fn serve(
    config: Arc<ServerConfig>,
    connections: usize,
    answers: Vec<Vec<u8>>,
) -> (u16, JoinHandle<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let port = listener.local_addr().expect("the bound address").port();
    let thread = std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut answers = answers.into_iter();
        for number in 1..=connections {
            let Ok((tcp, _)) = listener.accept() else {
                break;
            };
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
            let Ok(session) = ServerConnection::new(Arc::clone(&config)) else {
                break;
            };
            let mut tls = StreamOwned::new(session, tcp);
            loop {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    match tls.read(&mut byte) {
                        Ok(1) => head.push(byte[0]),
                        _ => break,
                    }
                }
                if !head.ends_with(b"\r\n\r\n") {
                    break;
                }
                seen.push((number, String::from_utf8_lossy(&head).into_owned()));
                let Some(answer) = answers.next() else {
                    break;
                };
                if tls.write_all(&answer).is_err() || tls.flush().is_err() {
                    break;
                }
            }
        }
        seen
    });
    (port, thread)
}

fn answer(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn trusting(pki: &Pki) -> Network {
    Network::trusting_also_for_tests(&pki.root).expect("the root of the test")
}

fn timeout(connect: f64, read: f64) -> Timeout {
    Timeout::pair(Some(Seconds::Float(connect)), Some(Seconds::Float(read)))
}

#[test]
fn a_get_with_params_headers_and_timeout() {
    let pki = pki(&["localhost", "127.0.0.1"]);
    let body = r#"{"forecast": [1.5, 2.5]}"#;
    let (port, server) = serve(
        Arc::clone(&pki.server),
        1,
        vec![answer("200 OK", "Content-Type: application/json\r\n", body)],
    );
    let arguments = Arguments {
        params: Some(Params::pairs([("lat", "52.5"), ("lon", "13.4")])),
        headers: Some(vec![(
            "Authorization".to_owned(),
            Some("Bearer token".to_owned()),
        )]),
        timeout: timeout(5.0, 10.0),
        ..Arguments::default()
    };
    let url = format!("https://127.0.0.1:{port}/forecast");
    let response = eos_requests::get(&trusting(&pki), &url, &arguments).expect("an answer");
    assert_eq!(response.status_code, 200);
    assert_eq!(
        response.url,
        format!("https://127.0.0.1:{port}/forecast?lat=52.5&lon=13.4")
    );
    assert_eq!(response.text().expect("the text"), body);
    assert!(response.json().is_ok());
    assert!(response.raise_for_status().is_ok());
    let seen = server.join().expect("the server");
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].1,
        format!(
            "GET /forecast?lat=52.5&lon=13.4 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             User-Agent: python-requests/2.34.2\r\nAccept-Encoding: gzip, deflate\r\n\
             Accept: */*\r\nConnection: keep-alive\r\nAuthorization: Bearer token\r\n\r\n"
        )
    );
}

#[test]
fn a_host_name_is_verified() {
    let pki = pki(&["localhost"]);
    let (port, server) = serve(
        Arc::clone(&pki.server),
        1,
        vec![answer("404 Not Found", "", "")],
    );
    let url = format!("https://localhost:{port}/x");
    let arguments = Arguments {
        timeout: Timeout::both(Seconds::Int(5)),
        ..Arguments::default()
    };
    let response = eos_requests::get(&trusting(&pki), &url, &arguments).expect("an answer");
    let error = response.raise_for_status().expect_err("a 404");
    assert_eq!(
        error.message(),
        format!("404 Client Error: Not Found for url: https://localhost:{port}/x")
    );
    let _ = server.join();
}

#[test]
fn a_websocket_verifies_the_certificate() {
    let pki = pki(&["127.0.0.1"]);
    let upgraded = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n".to_vec();
    let (port, server) = serve(Arc::clone(&pki.server), 2, vec![upgraded]);
    let url = format!("wss://127.0.0.1:{port}/api/websocket");
    let errors = [Network::new(), trusting(&pki)].map(|network| {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let error = network.websocket(&url, deadline).expect_err("a failure");
        error.message().to_owned()
    });
    // The second one got as far as the answer, which does not name the key.
    assert_eq!(
        errors,
        [
            "WebSocket: the connection failed",
            "WebSocket: the server did not upgrade the connection"
        ]
    );
    let seen = server.join().expect("the server");
    assert_eq!(seen.len(), 1);
    assert!(seen[0].1.starts_with("GET /api/websocket HTTP/1.1\r\n"));
}

#[test]
fn a_redirect_reuses_the_tls_connection() {
    let pki = pki(&["127.0.0.1"]);
    let (port, server) = serve(
        Arc::clone(&pki.server),
        1,
        vec![
            answer("302 Found", "Location: /next\r\n", ""),
            answer("200 OK", "", "done"),
        ],
    );
    let url = format!("https://127.0.0.1:{port}/first");
    let arguments = Arguments {
        timeout: Timeout::both(Seconds::Int(5)),
        ..Arguments::default()
    };
    let response = eos_requests::get(&trusting(&pki), &url, &arguments).expect("an answer");
    assert_eq!(response.content, b"done");
    assert_eq!(response.history.len(), 1);
    let seen = server.join().expect("the server");
    let connections: Vec<usize> = seen.iter().map(|(n, _)| *n).collect();
    assert_eq!(connections, [1, 1]);
    assert!(seen[1].1.starts_with("GET /next HTTP/1.1\r\n"));
}

fn ssl_error(network: &Network, url: &str) -> Error {
    let arguments = Arguments {
        timeout: Timeout::both(Seconds::Int(5)),
        ..Arguments::default()
    };
    let error = eos_requests::get(network, url, &arguments).expect_err("a failure");
    assert_eq!(error.class(), Class::SslError, "{}", error.message());
    assert!(error.is_instance("ConnectionError"));
    assert!(error.is_instance("RequestException"));
    error
}

#[test]
fn a_certificate_of_an_unknown_root_is_an_ssl_error() {
    let pki = pki(&["127.0.0.1"]);
    let (port, server) = serve(Arc::clone(&pki.server), 1, vec![]);
    let error = ssl_error(&Network::new(), &format!("https://127.0.0.1:{port}/"));
    assert_eq!(
        error.message(),
        format!(
            "HTTPSConnectionPool(host='127.0.0.1', port={port}): Max retries exceeded with \
             url: / (Caused by SSLError('EOS TLS: invalid peer certificate: UnknownIssuer'))"
        )
    );
    let _ = server.join();
}

#[test]
fn a_certificate_for_another_name_is_an_ssl_error() {
    let pki = pki(&["other.test"]);
    let (port, server) = serve(Arc::clone(&pki.server), 1, vec![]);
    let error = ssl_error(&trusting(&pki), &format!("https://127.0.0.1:{port}/"));
    assert!(
        error.message().contains("invalid peer certificate"),
        "{}",
        error.message()
    );
    let _ = server.join();
}

/// A plain TCP server that does `act` with the first connection.
fn plain(act: impl FnOnce(TcpStream) + Send + 'static) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let port = listener.local_addr().expect("the bound address").port();
    let thread = std::thread::spawn(move || {
        if let Ok((conn, _)) = listener.accept() {
            act(conn);
        }
    });
    (port, thread)
}

/// Reads what the client sent until it pauses.
fn drain(conn: &mut TcpStream) {
    let _ = conn.set_read_timeout(Some(Duration::from_millis(200)));
    let mut buffer = [0u8; 4096];
    loop {
        match conn.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

#[test]
fn a_server_without_tls_is_an_ssl_error() {
    let (port, server) = plain(|mut conn| {
        drain(&mut conn);
        let _ = conn.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        drain(&mut conn);
    });
    let error = ssl_error(&Network::new(), &format!("https://127.0.0.1:{port}/"));
    assert!(error.message().contains("EOS TLS: "), "{}", error.message());
    let _ = server.join();
}

#[test]
fn a_close_in_the_handshake_is_an_ssl_error() {
    let (port, server) = plain(|mut conn| {
        drain(&mut conn);
    });
    let error = ssl_error(&Network::new(), &format!("https://127.0.0.1:{port}/"));
    assert!(
        error
            .message()
            .contains("EOS TLS: the server closed the connection in the handshake"),
        "{}",
        error.message()
    );
    let _ = server.join();
}

#[test]
fn a_silent_server_times_out_in_the_handshake() {
    let (port, server) = plain(|conn| {
        std::thread::sleep(Duration::from_millis(1500));
        drop(conn);
    });
    let arguments = Arguments {
        timeout: timeout(0.3, 10.0),
        ..Arguments::default()
    };
    let url = format!("https://127.0.0.1:{port}/");
    let error = eos_requests::get(&Network::new(), &url, &arguments).expect_err("a timeout");
    assert_eq!(error.class(), Class::ReadTimeout);
    assert!(error.is_instance("Timeout"));
    assert_eq!(
        error.message(),
        format!(
            "HTTPSConnectionPool(host='127.0.0.1', port={port}): Read timed out. (read timeout=0.3)"
        )
    );
    let _ = server.join();
}

#[test]
fn the_notification_over_https_verifies_the_certificate() {
    let pki = pki(&["127.0.0.1"]);
    let (port, server) = serve(Arc::clone(&pki.server), 1, vec![]);
    let request = eos_requests::UrlRequest {
        url: format!("https://127.0.0.1:{port}/hook"),
        data: Some(b"{}".to_vec()),
        headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
        method: Some("POST".to_owned()),
    };
    let error = eos_requests::urlopen(&request, Some(Seconds::Float(5.0))).expect_err("a failure");
    assert_eq!(error.class(), Class::UrlError);
    assert_eq!(
        error.message(),
        "<urlopen error EOS TLS: invalid peer certificate: UnknownIssuer>"
    );
    let _ = server.join();
}
