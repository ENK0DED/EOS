//! The home coordinates of Home Assistant: the golden case of
//! `parity/targets/serverlocation.py`, and reads from a stand-in on 127.0.0.1.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Mutex,
    time::Duration,
};

use eos_coremodel::pyjson;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_requests::{Network, Pools, PreparedRequest, Reply, Timeout, Transport};
use eos_server::location;

#[test]
fn coordinates() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("server/location/coordinates")?.calls {
        let value = |name| Ok::<_, Error>(pyjson::loads(call.arg(name)?.as_str()?).expect("JSON"));
        let actual = match location::coordinates(&value("latitude")?, &value("longitude")?) {
            Some((latitude, longitude)) => {
                Golden::List(vec![Golden::Float(latitude), Golden::Float(longitude)])
            }
            None => Golden::Null,
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

/// Every answer goes to one read, also a redirect, and each request has the token.
#[test]
fn reads_one_answer_and_follows_no_redirect() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let api = format!("http://{}/api", listener.local_addr().expect("the address"));
    let home = r#"{"latitude": 48.137, "longitude": 11.575}"#;
    let long = format!(
        r#"{{"latitude": 1, "longitude": 2, "name": "{}"}}"#,
        "x".repeat(20_000)
    );
    let answers = [
        ("302 Found", format!("Location: {api}/other\r\n"), home),
        ("401 Unauthorized", String::new(), home),
        ("200 OK", String::new(), long.as_str()),
        ("200 OK", String::new(), "{"),
        ("200 OK", String::new(), home),
    ]
    .map(|(status, headers, body)| {
        let length = body.len();
        format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {length}\r\n\r\n{body}")
    });
    let expected = [None, None, None, None, Some((48.137, 11.575))];
    let server = std::thread::spawn(move || {
        answers.map(|answer| {
            let (mut stream, _) = listener.accept().expect("a connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("a timeout");
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).expect("a request");
                head.push(byte[0]);
            }
            stream.write_all(answer.as_bytes()).expect("the answer");
            String::from_utf8(head).expect("text")
        })
    });
    let read = expected.map(|_| location::read_home(&Network::new(), &api, "test-token"));
    assert_eq!(read, expected);
    for head in server.join().expect("the stand-in") {
        assert!(head.starts_with("GET /api/config HTTP/1.1\r\n"), "{head}");
        assert!(
            head.contains("Authorization: Bearer test-token\r\n"),
            "{head}"
        );
    }
    // The stand-in is gone.
    assert_eq!(
        location::read_home(&Network::new(), &api, "test-token"),
        None
    );
}

/// The timeout is five seconds, as in the reference.
#[test]
fn waits_five_seconds() {
    struct Slow(Mutex<Vec<Timeout>>);
    impl Transport for Slow {
        fn send(
            &self,
            _: &mut Pools,
            request: &PreparedRequest,
            timeout: &Timeout,
        ) -> eos_requests::Result<Reply> {
            self.0.lock().expect("the list").push(timeout.clone());
            Network::new().send(
                &mut Pools::default(),
                request,
                &Timeout::both(eos_requests::Seconds::Float(0.05)),
            )
        }
    }
    let silent = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let api = format!("http://{}/api", silent.local_addr().expect("the address"));
    let slow = Slow(Mutex::default());
    assert_eq!(location::read_home(&slow, &api, "test-token"), None);
    assert_eq!(
        *slow.0.lock().expect("the list"),
        [Timeout::both(eos_requests::Seconds::Int(5))]
    );
}
