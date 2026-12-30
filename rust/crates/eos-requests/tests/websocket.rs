//! The WebSocket client against a server of the test on 127.0.0.1. No golden: the reference
//! has no WebSocket client. TLS is tested in `tls.rs`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eos_requests::websocket::{MAX_MESSAGE_BYTES, accept_key};
use eos_requests::{Network, Result, Transport, WebSocket};

/// A server that reads one upgrade request, sends `answer(accept key)` and does `then`.
fn serve<T: Send + 'static>(
    answer: impl FnOnce(&str) -> Vec<u8> + Send + 'static,
    then: impl FnOnce(BufReader<TcpStream>) -> T + Send + 'static,
) -> (String, JoinHandle<(String, T)>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let address = listener.local_addr().expect("the address");
    let thread = std::thread::spawn(move || {
        let (tcp, _) = listener.accept().expect("a connection");
        tcp.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("a timeout");
        let mut stream = BufReader::new(tcp);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(stream.read_line(&mut head).expect("a request"), 0);
        }
        let key = head.split("Sec-WebSocket-Key: ").nth(1).expect("a key");
        let key = accept_key(key.lines().next().expect("a line"));
        stream.get_mut().write_all(&answer(&key)).expect("sent");
        (head, then(stream))
    });
    (format!("ws://{address}/api/websocket"), thread)
}

fn upgraded(key: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: WebSocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {key}\r\n\r\n"
    )
    .into_bytes()
}

fn frame(first: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![first];
    match payload.len() {
        n @ 0..=125 => frame.push(n as u8),
        n @ 126..=0xffff => {
            frame.push(126);
            frame.extend((n as u16).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend((n as u64).to_be_bytes());
        }
    }
    frame.extend(payload);
    frame
}

/// The first byte and the payload of a frame of the client, which has to be masked.
fn read_frame(stream: &mut impl Read) -> (u8, Vec<u8>) {
    let mut read = |n: usize| {
        let mut bytes = vec![0; n];
        stream.read_exact(&mut bytes).expect("a frame");
        bytes
    };
    let head = read(2);
    assert!(head[1] & 0x80 != 0, "not masked");
    let length = match head[1] & 0x7f {
        126 => usize::from(u16::from_be_bytes(read(2).try_into().expect("two"))),
        127 => u64::from_be_bytes(read(8).try_into().expect("eight")) as usize,
        n => usize::from(n),
    };
    let mask = read(4);
    let payload = read(length);
    let plain = payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m);
    (head[0], plain.collect())
}

fn connect(url: &str, wait: Duration) -> Result<WebSocket> {
    Network::new().websocket(url, Instant::now() + wait)
}

#[test]
fn accept_key_of_the_rfc() {
    let key = accept_key("dGhlIHNhbXBsZSBub25jZQ==");
    assert_eq!(key, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
}

#[test]
fn messages_of_every_length_with_fragments_and_a_ping() {
    let lengths = [0, 125, 126, 0xffff, 0x10000, 3_000_000];
    let (url, server) = serve(
        |key| {
            // In the same packet as the answer: nothing may get lost.
            let mut answer = upgraded(key);
            answer.extend(frame(0x01, "gr\u{fc}".as_bytes().split_at(3).0));
            answer.extend(frame(0x89, b"still there?"));
            answer.extend(frame(0x8a, b"unasked"));
            answer.extend(frame(0x00, "\u{fc}".as_bytes().split_at(1).1));
            answer.extend(frame(0x80, b"n"));
            answer
        },
        move |mut stream| {
            let pong = read_frame(&mut stream);
            for length in lengths {
                let (first, payload) = read_frame(&mut stream);
                assert_eq!((first, payload.len()), (0x81, length));
                let answer = frame(0x81, &payload);
                stream.get_mut().write_all(&answer).expect("sent");
            }
            [pong, read_frame(&mut stream)]
        },
    );
    let mut socket = connect(&url, Duration::from_secs(5)).expect("a connection");
    assert_eq!(socket.receive().expect("a greeting"), "gr\u{fc}n");
    for length in lengths {
        let text: String = ('a'..='z').cycle().take(length).collect();
        socket.send(&text).expect("sent");
        assert!(socket.receive().expect("an echo") == text, "{length}");
    }
    socket.close();
    let (head, frames) = server.join().expect("the server");
    assert!(
        head.starts_with("GET /api/websocket HTTP/1.1\r\nHost: 127.0.0.1:"),
        "{head}"
    );
    assert_eq!(
        frames,
        [
            (0x8a, b"still there?".to_vec()),
            (0x88, 1000_u16.to_be_bytes().to_vec())
        ]
    );
}

#[test]
fn invalid_answers_are_failures() {
    let upgrades: [fn(&str) -> Vec<u8>; 4] = [
        |_| b"HTTP/1.1 401 Unauthorized\r\n\r\n".to_vec(),
        |_| upgraded("another"),
        |key| format!("HTTP/1.1 101 x\r\nSec-WebSocket-Accept: {key}\r\n\r\n").into_bytes(),
        |_| b"HTTP/1.1 101 x\r\n".to_vec(),
    ];
    for (index, answer) in upgrades.into_iter().enumerate() {
        let (url, server) = serve(answer, drop);
        let error = connect(&url, Duration::from_secs(5)).expect_err("a failure");
        assert!(error.message().starts_with("WebSocket: "), "{index}");
        server.join().expect("the server");
    }
    // The length is only announced.
    let mut large = vec![0x81, 127];
    large.extend((MAX_MESSAGE_BYTES as u64 + 1).to_be_bytes());
    let mut fragments = frame(0x01, b"a");
    fragments.extend([0x80, 127]);
    fragments.extend((MAX_MESSAGE_BYTES as u64).to_be_bytes());
    for (frames, reason) in [
        (large, "the message is too large"),
        (fragments, "the message is too large"),
        (vec![0x81, 0x81, 0, 0, 0, 0, 0], "invalid frame"),
        (frame(0xc1, b"compressed"), "invalid frame"),
        (frame(0x09, b"a ping in parts"), "invalid frame"),
        (frame(0x82, b"binary"), "unexpected frame"),
        (frame(0x80, b"no start"), "unexpected frame"),
        (frame(0x81, b"\xff"), "the message is no text"),
        (frame(0x88, b""), "the server closed the connection"),
        (vec![0x81, 5, b'c', b'u'], "the connection failed"),
    ] {
        let (url, server) = serve(move |key| [upgraded(key), frames].concat(), drop);
        let mut socket = connect(&url, Duration::from_secs(5)).expect("a connection");
        let error = socket.receive().expect_err(reason);
        assert_eq!(error.message(), format!("WebSocket: {reason}"));
        server.join().expect("the server");
    }
}

/// The deadline holds for the whole connection, also when every byte arrives in time.
#[test]
fn a_slow_server_ends_at_the_deadline() {
    let (url, server) = serve(upgraded, |mut stream| {
        let mut bytes = frame(0x81, &[b'x'; 100]).into_iter();
        while let Some(byte) = bytes.next()
            && stream.get_mut().write_all(&[byte]).is_ok()
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        bytes.len()
    });
    let started = Instant::now();
    let mut socket = connect(&url, Duration::from_millis(200)).expect("a connection");
    let error = socket.receive().expect_err("the deadline");
    assert_eq!(error.message(), "WebSocket: no answer in time");
    assert!(started.elapsed() < Duration::from_secs(1));
    drop(socket);
    assert!(server.join().expect("the server").1 > 0);
}
