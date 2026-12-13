//! Every probe of `parity/rest/wire.py` against the server in process: the answers must be
//! the recorded answers of the reference (`parity/rest/wireanswers.json`) byte for byte,
//! with the `date` and `server` lines blanked.

mod common;

use std::time::Duration;

#[test]
fn wire_probes_answer_as_the_reference() {
    let document = common::json(&common::parity_rest().join("wireanswers.json"));
    assert_eq!(document["format"], "eos-wire/1");
    let probes: Vec<(String, Vec<u8>, Vec<u8>)> = document["probes"]
        .as_array()
        .unwrap_or_else(|| panic!("probes"))
        .iter()
        .map(|probe| {
            let field = |name: &str| {
                common::unzlib(&common::base64(probe[name].as_str().unwrap_or_default()))
            };
            (
                probe["label"].as_str().unwrap_or_default().to_owned(),
                field("sent_zlib"),
                field("answer_zlib"),
            )
        })
        .collect();
    assert!(probes.len() >= 100, "{} probes", probes.len());
    let server = common::Server::start(false);
    let addr = server.addr;
    // One connection per probe, all at once: each waits for 0.6 s of silence.
    let handles: Vec<_> = probes
        .into_iter()
        .map(|(label, sent, expected)| {
            std::thread::spawn(move || {
                let answer = common::exchange(addr, &sent, Duration::from_millis(600));
                (label, expected, common::normalized(&answer, addr.port()))
            })
        })
        .collect();
    let mut differing = Vec::new();
    for handle in handles {
        let (label, expected, answer) = handle.join().unwrap_or_else(|_| panic!("probe thread"));
        if expected != answer {
            differing.push(format!(
                "{label}:\n  reference: {:?}\n  answered:  {:?}",
                String::from_utf8_lossy(&expected[..expected.len().min(300)]),
                String::from_utf8_lossy(&answer[..answer.len().min(300)])
            ));
        }
    }
    assert!(differing.is_empty(), "{}", differing.join("\n"));
}
