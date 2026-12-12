//! A pickle that `load_grid_interpolator` rejects leaves nothing alive, also when its
//! containers hold themselves. The test has a binary of its own: it reads the memory of
//! the process.

use eos_scipy::gridinterpolator::{GridInterpolatorError, load_grid_interpolator};

/// Returns the resident memory of the process in bytes (`/proc/self/statm`, pages of
/// 4096 bytes on the platform of the reference).
fn resident() -> usize {
    let statm = std::fs::read_to_string("/proc/self/statm").expect("Linux");
    let pages: usize = statm
        .split_whitespace()
        .nth(1)
        .expect("the resident pages")
        .parse()
        .expect("a number");
    pages * 4096
}

/// Returns the pickle of a list of 1000 floats that also holds itself and a dict that
/// holds the list and itself.
fn cycle() -> Vec<u8> {
    // PROTO 4, EMPTY_LIST, MEMOIZE (0), MARK
    let mut pickled = vec![0x80, 0x04, b']', 0x94, b'('];
    for index in 0..1000_u16 {
        pickled.push(b'G');
        pickled.extend(f64::from(index).to_be_bytes());
    }
    // the list itself, EMPTY_DICT, MEMOIZE (1), the list as a key is not possible: the
    // dict holds the list and itself as values
    pickled.extend([b'h', 0x00, b'}', 0x94, b'(']);
    pickled.extend([b'K', 0x01, b'h', 0x00, b'K', 0x02, b'h', 0x01, b'u']);
    // APPENDS, STOP
    pickled.extend(*b"e.");
    pickled
}

#[test]
fn a_rejected_list_that_holds_itself_is_freed() {
    let pickled = cycle();
    let load = || {
        assert_eq!(
            load_grid_interpolator(&pickled),
            Err(GridInterpolatorError::NotAnInterpolator)
        );
    };
    for _ in 0..100 {
        load();
    }
    let before = resident();
    // Each load holds about 40 kB while it runs: 4000 loads that kept them would add
    // more than 100 MB.
    for _ in 0..4000 {
        load();
    }
    let grown = resident().saturating_sub(before);
    assert!(
        grown < 8 << 20,
        "the process grew by {grown} bytes over 4000 rejected pickles"
    );
}
