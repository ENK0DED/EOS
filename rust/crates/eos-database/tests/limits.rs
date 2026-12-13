//! What the port refuses where Python goes on, and values deeper than any stack.

use eos_database::compression::{gzip_compress, gzip_decompress};
use eos_database::pickle::{self, MAX_DEPTH, PickleError, Value};
use eos_numeric::PyException;

/// Runs a test on a thread with a stack of 2 MiB.
fn on_small_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(test)
        .expect("a thread")
        .join()
        .expect("the test ran");
}

fn nested_lists(depth: usize) -> Value {
    let mut value = Value::list(Vec::new());
    for _ in 0..depth {
        value = Value::list(vec![value]);
    }
    value
}

#[test]
fn dumps_refuses_a_value_deeper_than_its_limit() {
    on_small_stack(|| {
        // `MAX_DEPTH` levels below the top: the top list and `MAX_DEPTH - 1` lists in it.
        assert!(pickle::dumps(&nested_lists(MAX_DEPTH - 1), 5).is_ok());
        let error = pickle::dumps(&nested_lists(MAX_DEPTH), 5).expect_err("too deep");
        assert_eq!(error.class_name(), "NotImplementedError");
        assert!(matches!(error, PickleError::Unsupported(_)));
        // A million levels: refused, and dropped without recursion.
        assert!(pickle::dumps(&nested_lists(1_000_000), 5).is_err());
    });
}

#[test]
fn loads_reads_and_drops_a_deep_pickle() {
    on_small_stack(|| {
        let depth = 1_000_000;
        let mut data = vec![0x80, 5];
        data.extend(std::iter::repeat_n(b']', depth + 1));
        data.extend(std::iter::repeat_n(b'a', depth));
        data.push(b'.');
        let value = pickle::loads(&data).expect("a deep list");
        let mut level = value.clone();
        let mut count = 0;
        loop {
            let Value::List(list) = &level else {
                panic!("a list")
            };
            let next = list.items.borrow().first().cloned();
            match next {
                Some(inner) => level = inner,
                None => break,
            }
            count += 1;
        }
        assert_eq!(count, depth);
        drop(level);
        drop(value);
    });
}

#[test]
fn loads_refuses_what_it_does_not_build() {
    let refused: &[&[u8]] = &[
        b"\x80\x05\x8c\x01a\x8c\x01b\x93.",
        b"\x80\x02cdatetime\ndatetime\n.",
        b"F1.0\n.",
        b"I1\n.",
        b"S'a'\n.",
        b"T\x01\x00\x00\x00a.",
        b"U\x01a.",
        b"Va\n.",
        b"g1\n.",
        b"p1\n.",
        b"\x8f.",
        b"\x96\x00\x00\x00\x00\x00\x00\x00\x00.",
        b"\x98",
        b"\x81",
        b"\x80\x05\x8c\x1eakkudoktoreos.core.databaseabc\x8c\x1fDatabaseRecordProtocolLoadPhase\x93.",
        b"\x8c\x03\xed\xa0\x80.",
        b"(G\x7f\xf8\x00\x00\x00\x00\x00\x00K\x01d.",
    ];
    for data in refused {
        let error = pickle::loads(data).expect_err("refused");
        assert!(
            matches!(error, PickleError::Unsupported(_)),
            "{data:?}: {error:?}"
        );
    }
}

#[test]
fn dumps_refuses_other_protocols() {
    for protocol in [0, 1, 2, 3, 6] {
        assert!(matches!(
            pickle::dumps(&Value::None, protocol),
            Err(PickleError::Unsupported(_))
        ));
    }
}

#[test]
fn gzip_reads_what_it_writes() {
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 7) as u8).collect();
    let compressed = gzip_compress(&data, 9, 1.0).expect("compressed");
    assert_eq!(gzip_decompress(&compressed).expect("decompressed"), data);
}
