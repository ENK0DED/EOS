//! `load_grid_interpolator_file` reads a pickle as Python reads a file opened by its path:
//! as `load_grid_interpolator` (a `BytesIO`) where the two agree, and with the typed error
//! of what is not ported where Python's outcome depends on the buffer of the file.

use std::path::PathBuf;

use eos_numeric::PyException;
use eos_scipy::gridinterpolator::{
    GridInterpolatorError, PickleError, load_grid_interpolator, load_grid_interpolator_file,
};

/// A pickle of protocol 4 whose first frame holds `length` bytes, then `opcodes`.
fn framed(length: u64, opcodes: &[u8]) -> Vec<u8> {
    let mut pickled = b"\x80\x04\x95".to_vec();
    pickled.extend(length.to_le_bytes());
    pickled.extend(opcodes);
    pickled
}

/// The class and message of an outcome.
fn outcome(
    loaded: Result<eos_scipy::gridinterpolator::LinearGridInterpolator, GridInterpolatorError>,
) -> (String, String) {
    match loaded {
        Ok(linear) => ("loaded".into(), format!("{:?}", linear.grid())),
        Err(error) => (error.class_name().into(), error.to_string()),
    }
}

fn assert_refused(pickled: &[u8], what: &str) {
    match load_grid_interpolator_file(pickled) {
        Err(GridInterpolatorError::Pickle(PickleError::Unsupported(message))) => {
            assert!(message.contains(what), "{message}");
        }
        other => panic!(
            "not refused: {:?}",
            other.map(|l| l.grid().map(<[f64]>::len))
        ),
    }
}

#[test]
fn the_bundled_table_reads_the_same() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/akkudoktoreos/data/regular_grid_interpolator.pkl");
    let pickled = std::fs::read(path).expect("the bundled table");
    let from_bytes = load_grid_interpolator(&pickled).expect("loads");
    let from_file = load_grid_interpolator_file(&pickled).expect("loads");
    assert_eq!(from_bytes.grid(), from_file.grid());
    assert_eq!(from_bytes.values(), from_file.values());
}

#[test]
fn frames_that_end_between_opcodes_read_the_same() {
    let opcodes = b"J\x01\x00\x00\x00.";
    // The frame ends before the argument of `BININT`, after it, or after the pickle.
    for length in [0, 1, 5, 6, 7] {
        let pickled = framed(length, opcodes);
        assert_eq!(
            outcome(load_grid_interpolator(&pickled)),
            outcome(load_grid_interpolator_file(&pickled)),
            "{length}"
        );
    }
    let short = framed(1000, opcodes);
    assert_eq!(
        outcome(load_grid_interpolator_file(&short)),
        ("UnpicklingError".into(), "pickle data was truncated".into())
    );
}

#[test]
fn reads_across_the_end_of_a_frame_are_refused() {
    // Python: `File does not hold a RegularGridInterpolator.` with a buffer of 4096
    // bytes, `EOFError: Ran out of input` from a `BytesIO` or a buffer of 2 bytes.
    let crossing = framed(2, b"J\x01\x00\x00\x00.");
    assert_eq!(
        outcome(load_grid_interpolator(&crossing)).0,
        "EOFError".to_owned()
    );
    assert_refused(&crossing, "a read across the end of a frame");
    assert_refused(
        &framed(2, b"cnope\nfoo\n."),
        "a line across the end of a frame",
    );
}

#[test]
fn long_reads_beyond_the_end_are_refused() {
    let pickled = framed(131_072, b"J\x01\x00\x00\x00.");
    assert_eq!(
        outcome(load_grid_interpolator(&pickled)),
        ("UnpicklingError".into(), "pickle data was truncated".into())
    );
    assert_refused(&pickled, "a read of 131072 bytes beyond the end");
    // One byte less tries `peek` first and is truncated in Python too.
    assert_eq!(
        outcome(load_grid_interpolator_file(&framed(
            131_071,
            b"J\x01\x00\x00\x00."
        ))),
        ("UnpicklingError".into(), "pickle data was truncated".into())
    );
}

/// `BINBYTES8` or `BYTEARRAY8` of protocol 5 with a length, then three bytes and `STOP`.
fn bytes8(opcode: u8, length: u64) -> Vec<u8> {
    let mut pickled = vec![0x80, 0x05, opcode];
    pickled.extend(length.to_le_bytes());
    pickled.extend(b"xyz.");
    pickled
}

#[test]
fn long_reads_into_bytes_beyond_the_end_are_refused() {
    // Python allocates the bytes object first: `MemoryError` for 2**63 - 64 bytes,
    // `pickle data was truncated` where the allocation succeeds.
    let truncated = (
        "UnpicklingError".to_owned(),
        "pickle data was truncated".to_owned(),
    );
    for opcode in [0x8e, 0x96] {
        let huge = bytes8(opcode, (1 << 63) - 64);
        assert_eq!(outcome(load_grid_interpolator(&huge)), truncated);
        assert_refused(&huge, "bytes object");
        assert_refused(
            &bytes8(opcode, 131_072),
            "a read of 131072 bytes into a bytes object",
        );
        // Shorter than `PREFETCH`: truncated in Python too.
        assert_eq!(
            outcome(load_grid_interpolator_file(&bytes8(opcode, 131_071))),
            truncated
        );
    }
}
