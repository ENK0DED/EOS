//! The client against a stand-in broker on 127.0.0.1.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eos_parity::{Case, Report, Value as Golden};

use eos_mqtt::{Client, Connection, Event, Message, Options, Timing};

const PATIENCE: Duration = Duration::from_secs(10);

fn timing() -> Timing {
    Timing {
        connect: Duration::from_secs(2),
        keep_alive: Duration::from_secs(20),
        first_retry: Duration::from_millis(20),
        last_retry: Duration::from_millis(80),
        stop: Duration::from_millis(700),
    }
}

fn message(topic: &str, payload: &str) -> Message {
    Message {
        topic: topic.to_owned(),
        payload: payload.to_owned(),
    }
}

fn options(port: u16) -> Options {
    Options {
        host: "127.0.0.1".to_owned(),
        port,
        login: Some(("user".to_owned(), Some("stand-in".to_owned()))),
        greeting: message("eos/status", "online"),
        farewell: message("eos/status", "offline"),
    }
}

fn start(port: u16, timing: Timing) -> (Client, Receiver<Event>) {
    start_with(options(port), timing)
}

fn start_with(options: Options, timing: Timing) -> (Client, Receiver<Event>) {
    let (sender, events) = channel();
    let client = Client::start(
        options,
        timing,
        Box::new(move |event| {
            let _ = sender.send(event);
        }),
    )
    .unwrap();
    (client, events)
}

struct Broker(TcpListener);

impl Broker {
    fn new() -> (Self, u16) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        (Self(listener), port)
    }

    /// The next connection, after its `CONNECT` was read and answered with `code`.
    fn accept(&self, code: u8) -> (Session, Vec<u8>) {
        let end = Instant::now() + PATIENCE;
        loop {
            match self.0.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(PATIENCE)).unwrap();
                    let mut session = Session(stream);
                    let connect = session.packet().unwrap();
                    session.0.write_all(&[0x20, 2, 0, code]).unwrap();
                    return (session, connect);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < end => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("no connection: {e}"),
            }
        }
    }
}

struct Session(TcpStream);

impl Session {
    /// The next packet with its header, `None` at the end of the connection.
    fn packet(&mut self) -> Option<Vec<u8>> {
        let mut packet = vec![0];
        self.0.read_exact(&mut packet).ok()?;
        let (mut length, mut shift) = (0, 0);
        loop {
            let mut byte = [0];
            self.0.read_exact(&mut byte).ok()?;
            packet.push(byte[0]);
            length |= usize::from(byte[0] & 0x7F) << shift;
            shift += 7;
            if byte[0] & 0x80 == 0 {
                break;
            }
        }
        let mut body = vec![0; length];
        self.0.read_exact(&mut body).ok()?;
        packet.extend(body);
        Some(packet)
    }

    /// The next `PUBLISH`: first byte, identifier, topic and payload.
    fn published(&mut self) -> (u8, [u8; 2], String, String) {
        let packet = self.packet().expect("a message");
        let start = 1 + packet[1..].iter().position(|b| b & 0x80 == 0).unwrap() + 1;
        let body = &packet[start..];
        let length = usize::from(u16::from_be_bytes([body[0], body[1]]));
        let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
        (
            packet[0],
            [body[2 + length], body[3 + length]],
            text(&body[2..2 + length]),
            text(&body[4 + length..]),
        )
    }

    fn confirm(&mut self, id: [u8; 2]) {
        self.0.write_all(&[0x40, 2, id[0], id[1]]).unwrap();
    }
}

fn until(mut condition: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !condition() {
        assert!(Instant::now() < end, "nothing happened");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn hex(packet: &[u8]) -> Golden {
    let digits: String = packet.iter().map(|byte| format!("{byte:02x}")).collect();
    digits.into()
}

/// The packets of paho (`parity/targets/adapterstages.py:_wire`), byte for byte.
#[test]
fn the_packets_are_those_of_the_reference() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("adapterstages/wire")?.calls {
        let (broker, port) = Broker::new();
        let text = |value: &Golden| value.as_str().ok().map(str::to_owned);
        let login = call.arg("login")?.as_list()?;
        let base = call.arg("base_topic")?.as_str()?;
        let status = format!("{base}/status");
        let options = Options {
            login: text(&login[0]).map(|user| (user, text(&login[1]))),
            greeting: message(&status, "online"),
            farewell: message(&status, "offline"),
            ..options(port)
        };
        let (mut client, _events) = start_with(options, timing());
        for (name, payload) in [
            ("state", "idle"),
            ("attributes", "{\"operation_mode_factor\": 0.5}"),
        ] {
            let topic = format!("{base}/eos_battery1/{name}");
            client.publish(message(&topic, payload)).unwrap();
        }
        let sessions = call.arg("sessions")?.as_list()?;
        let mut packets = vec![];
        for (number, session) in sessions.iter().enumerate() {
            let code = u8::try_from(session.as_list()?[0].as_i64()?).unwrap();
            let count = session.as_list()?[1].as_usize()?;
            let (mut session, connect) = broker.accept(code);
            let mut read = vec![hex(&connect)];
            for _ in 0..count {
                read.push(hex(&session.packet().unwrap()));
            }
            if number + 1 == sessions.len() && code == 0 {
                std::thread::scope(|scope| {
                    scope.spawn(|| client.stop());
                    while let Some(packet) = session.packet() {
                        read.push(hex(&packet));
                    }
                    drop(session);
                });
            }
            packets.push(Golden::List(read));
        }
        report.add(call.compare_result(Golden::List(packets)));
    }
    report.finish();
    Ok(())
}

/// What the client does with the packets of a broker and at a stop, step by step as paho
/// (`parity/targets/adapterstages.py:_exchange`).
fn exchange(steps: &[Golden]) -> Result<Golden, eos_parity::Error> {
    let (broker, port) = Broker::new();
    let options = Options {
        login: None,
        ..options(port)
    };
    let (mut client, received) = start_with(options, timing());
    let mut events = vec![];
    let mut deliveries = vec![];
    let mut session: Option<Session> = None;
    let mut outcomes = vec![];
    for step in steps {
        let step = step.as_list()?;
        let count = || step[1].as_usize();
        outcomes.push(match step[0].as_str()? {
            "publish" => {
                for _ in 0..count()? {
                    let number = deliveries.len();
                    let message = message(&format!("eos/{number}"), &number.to_string());
                    deliveries.push(client.publish(message).unwrap());
                }
                Golden::Null
            }
            "accept" => {
                session = Some(broker.accept(0).0);
                Golden::Null
            }
            "read" => {
                let session = session.as_mut().unwrap();
                let packets = (0..count()?).map(|_| hex(&session.packet().unwrap()));
                Golden::List(packets.collect())
            }
            "send" => {
                let digits = step[1].as_str()?;
                let bytes: Vec<u8> = (0..digits.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
                    .collect();
                session.as_mut().unwrap().0.write_all(&bytes).unwrap();
                Golden::Null
            }
            "settled" => {
                let delivery = &deliveries[count()?];
                until(|| {
                    events.extend(received.try_iter());
                    delivery.is_confirmed() || events.iter().any(|event| *event != Event::Connected)
                });
                delivery.is_confirmed().into()
            }
            "close" => {
                session = None;
                Golden::Null
            }
            "stop" => {
                let mut session = session.take().unwrap();
                std::thread::scope(|scope| {
                    scope.spawn(|| client.stop());
                    let packets = std::iter::from_fn(|| session.packet());
                    let packets = Golden::List(packets.map(|packet| hex(&packet)).collect());
                    drop(session);
                    packets
                })
            }
            other => panic!("unknown step {other}"),
        });
    }
    events.extend(received.try_iter());
    let events = events.into_iter().map(|event| match event {
        Event::Connected => Golden::list(["connected"]),
        Event::Refused(reason) => Golden::list(["refused", reason]),
        Event::Disconnected(reason) => Golden::list(["disconnected", reason]),
        Event::Unreachable => Golden::list(["unreachable"]),
    });
    let confirmed = deliveries.iter().enumerate();
    let confirmed = confirmed.filter(|(_, delivery)| delivery.is_confirmed());
    Ok(Golden::List(vec![
        Golden::List(outcomes),
        Golden::List(events.collect()),
        Golden::List(confirmed.map(|(n, _)| Golden::Int(n as i64)).collect()),
    ]))
}

#[test]
fn the_client_does_what_the_reference_does() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("adapterstages/exchange")?.calls {
        report.add(call.compare_result(exchange(call.arg("steps")?.as_list()?)?));
    }
    report.finish();
    Ok(())
}

/// paho sends all messages from before its first login at once, here 26. This client keeps
/// the limit there too, so that a stop does not deliver what is outdated by then.
#[test]
fn messages_from_before_the_login_keep_the_limit() -> Result<(), eos_parity::Error> {
    let steps = |steps: &[(&str, i64)]| -> Vec<Golden> {
        let step =
            |&(name, count): &(&str, i64)| Golden::List(vec![name.into(), Golden::Int(count)]);
        steps.iter().map(step).collect()
    };
    let steps = steps(&[("publish", 25), ("accept", 0), ("read", 20), ("stop", 0)]);
    let outcome = exchange(&steps)?;
    let outcomes = outcome.as_list()?[0].as_list()?;
    assert_eq!(outcomes[2].as_list()?.len(), 20);
    assert_eq!(outcomes[3], Golden::list(["e000"]));
    Ok(())
}

#[test]
fn a_login_too_long_for_mqtt_is_refused_and_never_cut() {
    let (broker, port) = Broker::new();
    let start = |user: &str, password: &str| {
        let options = Options {
            login: Some((user.to_owned(), Some(password.to_owned()))),
            ..options(port)
        };
        Client::start(options, timing(), Box::new(|_| {}))
    };
    let longest = format!("\u{fc}{}", "u".repeat(65_533));
    let too_long = format!("{longest}u");
    // The thread of paho ends there unnoticed, and nothing is delivered any more.
    for (user, password, text) in [
        (too_long.as_str(), "", "MQTT user name is too long."),
        ("user", &too_long, "MQTT password is too long."),
    ] {
        let Err(error) = start(user, password) else {
            panic!("a login of {} bytes", too_long.len())
        };
        assert_eq!(error.to_string(), text);
    }
    let _client = start(&longest, "stand-in").unwrap();
    let (_session, connect) = broker.accept(0);
    let login = [b"\xff\xff", longest.as_bytes(), b"\x00\x08stand-in"].concat();
    assert!(connect.ends_with(&login));
}

#[test]
fn messages_wait_for_the_connection_and_keep_their_order() {
    let (broker, port) = Broker::new();
    let (mut client, events) = start(port, timing());
    let deliveries: Vec<_> = (0..45)
        .map(|n| {
            client
                .publish(message(&format!("eos/{n}/state"), &n.to_string()))
                .unwrap()
        })
        .collect();
    let (mut session, connect) = broker.accept(0);
    assert_eq!(
        connect,
        b"\x10\x31\x00\x04MQTT\x04\xee\x00\x3c\x00\x00\x00\x0aeos/status\x00\x07offline\x00\x04user\x00\x08stand-in"
    );
    assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Connected));
    let greeting = session.published();
    assert_eq!(
        (greeting.0, greeting.2.as_str(), greeting.3.as_str()),
        (0x33, "eos/status", "online")
    );
    session.confirm(greeting.1);
    for (n, delivery) in deliveries.iter().enumerate() {
        let (kind, id, topic, payload) = session.published();
        assert_eq!(
            (kind, topic, payload),
            (0x33, format!("eos/{n}/state"), n.to_string())
        );
        assert!(!delivery.is_confirmed());
        session.confirm(id);
        until(|| delivery.is_confirmed());
    }
    // An orderly end: the farewell, then DISCONNECT.
    let end = std::thread::spawn(move || {
        client.stop();
        client.stop();
    });
    let farewell = session.published();
    assert_eq!((farewell.0, farewell.3.as_str()), (0x33, "offline"));
    assert_eq!(session.packet().unwrap(), [0xE0, 0]);
    assert!(session.packet().is_none());
    drop(session);
    end.join().unwrap();
    assert!(events.try_recv().is_err());
}

/// The wake-up for a message must not get lost while another one is written.
#[test]
fn a_message_handed_over_during_a_write_is_sent() {
    let (broker, port) = Broker::new();
    let (client, _events) = start(port, timing());
    let (mut session, _) = broker.accept(0);
    session.published();
    // More than the buffers of the sockets hold: the write waits for the broker to read.
    client.publish(message("a", &"x".repeat(16 << 20))).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    client.publish(message("b", "2")).unwrap();
    assert_eq!(session.published().2, "a");
    assert_eq!(session.published().2, "b");
}

#[test]
fn a_lost_connection_repeats_what_was_not_confirmed() {
    let (broker, port) = Broker::new();
    let (client, events) = start(port, timing());
    let (mut session, _) = broker.accept(0);
    session.published();
    let first = client.publish(message("a", "1")).unwrap();
    let second = client.publish(message("b", "2")).unwrap();
    let (_, id, _, _) = session.published();
    session.confirm(id);
    session.published();
    until(|| first.is_confirmed());
    drop(session);
    assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Connected));
    assert_eq!(
        events.recv_timeout(PATIENCE),
        Ok(Event::Disconnected("Unspecified error"))
    );
    assert!(!second.is_confirmed());
    let third = client.publish(message("c", "3")).unwrap();
    let (mut session, _) = broker.accept(0);
    let sent: Vec<_> = (0..4).map(|_| session.published()).collect();
    assert_eq!(
        sent.iter()
            .map(|(kind, _, topic, _)| (*kind, topic.as_str()))
            .collect::<Vec<_>>(),
        [
            (0x33, "eos/status"),
            // The greeting of the former connection had no confirmation either.
            (0x3B, "eos/status"),
            (0x3B, "b"),
            (0x33, "c")
        ]
    );
    for (_, id, _, _) in sent {
        session.confirm(id);
    }
    until(|| second.is_confirmed() && third.is_confirmed());
}

#[test]
fn a_refused_login_ends_the_client() {
    for (code, reason) in [
        (3, "Server unavailable"),
        (4, "Bad user name or password"),
        (5, "Not authorized"),
        (77, "Unspecified error"),
    ] {
        let (broker, port) = Broker::new();
        let (client, events) = start(port, timing());
        let waiting = client.publish(message("a", "1")).unwrap();
        let (mut session, _) = broker.accept(code);
        assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Refused(reason)));
        assert!(session.packet().is_none());
        // The thread is gone, and its listener with it.
        assert!(events.recv_timeout(PATIENCE).is_err());
        assert!(!waiting.is_confirmed());
        assert!(client.publish(message("a", "1")).is_ok());
    }
}

#[test]
fn an_old_broker_gets_the_older_protocol_and_a_client_identifier() {
    let (broker, port) = Broker::new();
    let (_client, events) = start(port, timing());
    broker.accept(2);
    let (_, connect) = broker.accept(1);
    assert_eq!(&connect[2..8], b"\x00\x04MQTT");
    assert_eq!(&connect[12..14], [0, 22]);
    assert!(connect[14..36].iter().all(u8::is_ascii_alphanumeric));
    let (_session, connect) = broker.accept(0);
    assert_eq!(&connect[2..11], b"\x00\x06MQIsdp\x03");
    assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Connected));
}

#[test]
fn an_unreachable_broker_is_tried_again_and_does_not_hold_up_the_end() {
    let (broker, port) = Broker::new();
    drop(broker);
    let (mut client, events) = start(port, timing());
    for _ in 0..3 {
        assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Unreachable));
    }
    let begin = Instant::now();
    client.stop();
    assert!(begin.elapsed() < Duration::from_millis(500));
}

#[test]
fn a_silent_broker_is_pinged_then_left() {
    let (broker, port) = Broker::new();
    let (_client, events) = start(
        port,
        Timing {
            keep_alive: Duration::from_millis(150),
            ..timing()
        },
    );
    let (mut session, _) = broker.accept(0);
    session.published();
    assert_eq!(session.packet().unwrap(), [0xC0, 0]);
    session.0.write_all(&[0xD0, 0]).unwrap();
    assert_eq!(session.packet().unwrap(), [0xC0, 0]);
    assert!(session.packet().is_none());
    assert_eq!(events.recv_timeout(PATIENCE), Ok(Event::Connected));
    assert_eq!(
        events.recv_timeout(PATIENCE),
        Ok(Event::Disconnected("Keep alive timeout"))
    );
}

#[test]
fn a_server_that_is_no_broker_is_left() {
    let (broker, port) = Broker::new();
    let (mut client, events) = start(port, timing());
    let (_session, _) = {
        let end = Instant::now() + PATIENCE;
        loop {
            match broker.0.accept() {
                Ok((mut stream, address)) => {
                    stream.write_all(b" \x7f\x00 no broker").unwrap();
                    stream.write_all(&[0x20, 3, 0, 0, 0]).unwrap();
                    break (stream, address);
                }
                Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(2)),
                Err(e) => panic!("{e}"),
            }
        }
    };
    // Neither a broker nor a connection: the end keeps its limit.
    let begin = Instant::now();
    client.stop();
    assert!(begin.elapsed() < Duration::from_secs(1));
    assert!(!matches!(events.try_recv(), Ok(Event::Connected)));
}

#[test]
fn a_broker_that_reads_nothing_does_not_hold_up_the_end() {
    let (broker, port) = Broker::new();
    let (mut client, _events) = start(port, timing());
    let (session, _) = broker.accept(0);
    let payload = "x".repeat(1 << 20);
    for _ in 0..19 {
        client.publish(message("a", &payload)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(50));
    let begin = Instant::now();
    client.stop();
    assert!(begin.elapsed() < Duration::from_millis(1300));
    drop(session);
}

#[test]
fn wrong_topics_are_refused_and_the_login_stays_out_of_the_log() {
    let (broker, port) = Broker::new();
    drop(broker);
    let (client, _events) = start(port, timing());
    for (topic, text) in [
        ("eos/a+b", "Publish topic cannot contain wildcards."),
        ("eos/#", "Publish topic cannot contain wildcards."),
        ("", "Invalid topic."),
        (&"x".repeat(65_536), "Publish topic is too long."),
    ] {
        assert_eq!(client.publish(message(topic, "")).unwrap_err().0, text);
    }
    let shown = format!("{:?}", options(port));
    assert!(
        !shown.contains("stand-in") && !shown.contains("user"),
        "{shown}"
    );
}
