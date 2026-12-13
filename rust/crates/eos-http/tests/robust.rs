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
