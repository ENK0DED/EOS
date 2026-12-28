//! The limits of the port that requests does not have ([`eos_requests::MAX_ANSWER_BYTES`]):
//! a server that sends without end, or a small body that decompresses without end, makes
//! the call fail with a `ConnectionError` instead of filling the memory. No golden:
//! Python reads such an answer until it runs out of memory.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

use eos_requests::{Arguments, Class, Network, Seconds, Timeout};

/// A server that answers one request with `head` and then `block`, again and again until
/// the client goes if `repeat`. Its thread returns how many bytes it sent.
fn endless(head: &'static [u8], block: Vec<u8>, repeat: bool) -> (u16, JoinHandle<usize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let port = listener.local_addr().expect("the bound address").port();
    let thread = std::thread::spawn(move || {
        let Ok((mut conn, _)) = listener.accept() else {
            return 0;
        };
        let mut request = Vec::new();
        let mut byte = [0u8; 1];
        while !request.ends_with(b"\r\n\r\n") && conn.read(&mut byte).is_ok_and(|n| n == 1) {
            request.push(byte[0]);
        }
        if conn.write_all(head).is_err() {
            return 0;
        }
        let mut sent = head.len();
        while conn.write_all(&block).is_ok() {
            sent += block.len();
            if !repeat {
                break;
            }
        }
        sent
    });
    (port, thread)
}

/// What the port tells of an error has no path, no phrase and no line of the server.
#[test]
fn what_an_error_tells_is_ours() {
    let told = |head: &'static [u8], header: &str| {
        let (port, thread) = endless(head, Vec::new(), false);
        let arguments = Arguments {
            timeout: Timeout::both(Seconds::Int(10)),
            headers: Some(vec![("X-Key".into(), Some(header.into()))]),
            ..Arguments::default()
        };
        let url = format!("http://ken:pw@127.0.0.1:{port}/private?key=secret");
        let network = Network::new();
        let error = eos_requests::get(&network, &url, &arguments)
            .and_then(|answer| answer.raise_for_status().map(|()| answer))
            .expect_err("a failure");
        if header == "x" {
            thread.join().expect("the server ends");
        }
        (error.told().replace(&port.to_string(), "PORT"), error)
    };
    let (text, error) = told(
        b"HTTP/1.1 404 17 Bright Avenue\r\nContent-Length: 0\r\n\r\n",
        "x",
    );
    assert_eq!(text, "404 Client Error for url: http://127.0.0.1:PORT");
    assert!(error.message().contains("17 Bright Avenue"), "as requests");
    assert_eq!(
        told(b"17 Bright Avenue\r\n\r\n", "x").0,
        "('Connection aborted.', BadStatusLine)"
    );
    assert_eq!(
        told(b"", "secret\nvalue").0,
        "Invalid leading whitespace, reserved character(s), or return character(s) in the value \
         of a header"
    );
    let free = TcpListener::bind("127.0.0.1:0").expect("a port of 127.0.0.1");
    let port = free.local_addr().expect("the bound address").port();
    drop(free);
    let error = eos_requests::get(
        &Network::new(),
        &format!("http://127.0.0.1:{port}/private?key=secret"),
        &Arguments::default(),
    )
    .expect_err("nobody listens");
    assert!(error.told().contains("Max retries exceeded (Caused by"));
    assert!(!error.told().contains("private"), "{}", error.told());
    assert!(error.message().contains("/private?key=secret"));
}

fn fails_beyond_the_limit(head: &'static [u8], block: Vec<u8>, repeat: bool) {
    let (port, thread) = endless(head, block, repeat);
    let arguments = Arguments {
        timeout: Timeout::both(Seconds::Int(10)),
        ..Arguments::default()
    };
    let outcome = eos_requests::get(
        &Network::new(),
        &format!("http://127.0.0.1:{port}/"),
        &arguments,
    );
    let error = outcome.expect_err("no answer beyond the limit");
    assert_eq!(error.class(), Class::ConnectionError);
    assert_eq!(
        error.message(),
        format!(
            "EOS: the answer exceeds the limit of {} bytes",
            eos_requests::MAX_ANSWER_BYTES
        )
    );
    let sent = thread.join().expect("the server ends when the client goes");
    // What the client read, and what the socket buffers took in on top.
    assert!(
        sent < eos_requests::MAX_ANSWER_BYTES + (16 << 20),
        "the client went only after {sent} bytes"
    );
}

#[test]
fn a_body_without_end_fails() {
    fails_beyond_the_limit(
        b"HTTP/1.1 200 OK\r\nContent-Length: 1000000000000\r\n\r\n",
        vec![b'x'; 1 << 20],
        true,
    );
}

#[test]
fn chunks_without_end_fail() {
    let mut block = b"100000\r\n".to_vec();
    block.extend(vec![b'x'; 1 << 20]);
    block.extend(b"\r\n");
    fails_beyond_the_limit(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
        block,
        true,
    );
}

#[test]
fn a_body_without_length_or_end_fails() {
    fails_beyond_the_limit(b"HTTP/1.1 200 OK\r\n\r\n", vec![b'x'; 1 << 20], true);
}

#[test]
fn trailers_without_end_fail() {
    // Bytes that never reach the body: the limit is on what the server sends.
    fails_beyond_the_limit(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n",
        b"X-Trailer: value\r\n".repeat(1 << 14),
        true,
    );
}

/// The bits of a deflate stream, least significant first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u32,
}

impl Bits {
    /// `count` bits of `value`, its lowest first.
    fn put(&mut self, value: u32, count: u32) {
        for i in 0..count {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 == 1
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 1 << (self.used % 8);
            }
            self.used += 1;
        }
    }

    /// A Huffman code of `count` bits, its highest bit first.
    fn code(&mut self, code: u32, count: u32) {
        for i in (0..count).rev() {
            self.put((code >> i) & 1, 1);
        }
    }
}

#[test]
fn a_gzip_body_that_decompresses_without_end_fails() {
    // A gzip member of one block with fixed codes: the literal "x", then matches of
    // length 258 at distance 1, 103 MB of "x" from 650 kB.
    let mut bits = Bits::default();
    bits.put(1, 1); // BFINAL
    bits.put(1, 2); // BTYPE: fixed codes
    bits.code(0x30 + u32::from(b'x'), 8);
    for _ in 0..400_000 {
        bits.code(0b1100_0101, 8); // length 258 (symbol 285)
        bits.code(0, 5); // distance 1
    }
    let mut body = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    body.extend(bits.bytes);
    assert!(body.len() < eos_requests::MAX_ANSWER_BYTES / 64);
    fails_beyond_the_limit(
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n",
        body,
        false,
    );
}
