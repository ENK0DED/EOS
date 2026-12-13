//! Replays `requests/client/inflate` of `parity/targets/requestsclient.py`: zlib 1.3.1's
//! `inflate` behind `zlib.decompressobj`, fed as urllib3 feeds it.

use eos_parity::{Case, Error, Report, Value as Golden};
use eos_requests::inflate::{Decompress, Wrap, crc32_of};

fn digest(bytes: &[u8]) -> Golden {
    Golden::list([
        Golden::Int(i64::try_from(bytes.len()).unwrap_or(i64::MAX)),
        Golden::Int(i64::from(crc32_of(bytes))),
    ])
}

/// `inflate(wbits, data, chunk, max_length)` of the recorder.
fn inflate(wbits: i64, data: &[u8], chunk: usize, max_length: usize) -> Golden {
    let wrap = match wbits {
        15 => Wrap::Zlib,
        31 => Wrap::Gzip,
        _ => Wrap::Raw,
    };
    let mut obj = Decompress::new(wrap);
    let mut calls = Vec::new();
    let mut output = Vec::new();
    let pieces: Vec<&[u8]> = if chunk == 0 {
        vec![data]
    } else {
        data.chunks(chunk).collect()
    };
    for piece in pieces {
        let mut buf = obj.unconsumed_tail().to_vec();
        buf.extend_from_slice(piece);
        loop {
            match obj.decompress(&buf, max_length) {
                Ok(out) => {
                    output.extend_from_slice(&out);
                    let mut entry = vec![
                        Golden::Int(i64::try_from(out.len()).unwrap_or(i64::MAX)),
                        Golden::Int(i64::from(crc32_of(&out))),
                        Golden::Bool(obj.eof()),
                        Golden::Int(i64::try_from(obj.unconsumed_tail().len()).unwrap_or(0)),
                    ];
                    if let Golden::List(items) = digest(obj.unused_data()) {
                        entry.extend(items);
                    }
                    calls.push(Golden::List(entry));
                }
                Err(error) => {
                    calls.push(Golden::list([
                        Golden::from("error"),
                        Golden::from(error.0.as_str()),
                    ]));
                    return Golden::map([
                        ("calls", Golden::List(calls)),
                        ("flush", Golden::Null),
                        ("output", digest(&output)),
                    ]);
                }
            }
            if obj.unconsumed_tail().is_empty() {
                break;
            }
            buf = obj.unconsumed_tail().to_vec();
        }
    }
    let flushed = obj.flush();
    Golden::map([
        ("calls", Golden::List(calls)),
        ("flush", digest(&flushed)),
        ("output", digest(&output)),
    ])
}

#[test]
fn inflate_as_zlib_answers() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("requests/client/inflate")?.calls {
        let actual = inflate(
            call.arg("wbits")?.as_i64()?,
            call.arg("data")?.as_bytes()?,
            call.arg("chunk")?.as_usize()?,
            call.arg("max_length")?.as_usize()?,
        );
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
