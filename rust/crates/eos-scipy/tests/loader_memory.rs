//! A pickle that `load_grid_interpolator` rejects leaves nothing alive, also when its
//! containers hold themselves, and the memory a load takes while it runs is linear in the
//! length of the pickle. The tests have a binary of their own: they read the memory of the
//! process, one at a time.

use std::sync::Mutex;

use eos_scipy::gridinterpolator::{GridInterpolatorError, load_grid_interpolator};

/// The tests measure the whole process: one runs at a time.
static SERIAL: Mutex<()> = Mutex::new(());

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

/// Returns the largest resident memory of the process since the last
/// [`reset_peak`], in bytes (`VmHWM` of `/proc/self/status`).
fn peak() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux");
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .expect("the peak resident memory");
    let kilobytes: usize = line
        .trim_start_matches("VmHWM:")
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .expect("a number");
    kilobytes * 1024
}

/// Sets the peak resident memory of the process to its resident memory now.
fn reset_peak() {
    std::fs::write("/proc/self/clear_refs", "5").expect("Linux 4.0 or later");
}

/// Returns a pickle of protocol 3 of a list of `count` arrays whose states all name one
/// string of `length` characters as their data (numpy reads a string as the Latin-1 text
/// of a Python 2 pickle). 256 arrays over 65536 characters are 72,812 bytes so; the
/// reviewer's dump of the same list by Python's pickler is 76,711.
fn shared_latin1(count: usize, length: u32) -> Vec<u8> {
    // PROTO 3, EMPTY_LIST, MARK
    let mut pickled = b"\x80\x03](".to_vec();
    for index in 0..count {
        if index == 0 {
            // _reconstruct (memo 1), numpy.ndarray (memo 2)
            pickled.extend(b"cnumpy._core.multiarray\n_reconstruct\nq\x01cnumpy\nndarray\nq\x02");
        } else {
            pickled.extend(b"h\x01h\x02");
        }
        // (ndarray, (0,), b'b'), REDUCE, then the state: MARK, version 1, (length,)
        pickled.extend(b"K\x00\x85C\x01b\x87R(K\x01J");
        pickled.extend(length.to_le_bytes());
        pickled.push(0x85);
        if index == 0 {
            // numpy.dtype('u1', False, True) with its state (memo 3), False, the string
            // (memo 4)
            pickled.extend(
                b"cnumpy\ndtype\n(\x8c\x02u1\x89\x88tR(K\x03\x8c\x01|NNNJ\xff\xff\xff\xff\
                  J\xff\xff\xff\xffK\x00tbq\x03\x89X",
            );
            pickled.extend(length.to_le_bytes());
            pickled.extend(std::iter::repeat_n(b'a', length as usize));
            pickled.extend(b"q\x04");
        } else {
            pickled.extend(b"h\x03\x89h\x04");
        }
        // TUPLE, BUILD
        pickled.extend(b"tb");
    }
    // APPENDS, STOP
    pickled.extend(b"e.");
    pickled
}

#[test]
fn arrays_that_share_one_string_share_its_encoding() {
    let _serial = SERIAL.lock().expect("no test panicked");
    let pickled = shared_latin1(256, 65536);
    assert!(pickled.len() < 80_000, "{} bytes", pickled.len());
    let before = resident();
    reset_peak();
    assert_eq!(
        load_grid_interpolator(&pickled),
        Err(GridInterpolatorError::NotAnInterpolator)
    );
    // An encoding for each array would be 256 times 64 KiB, 16 MiB.
    let grown = peak().saturating_sub(before);
    assert!(
        grown < 4 << 20,
        "the load of {} bytes took {grown} bytes",
        pickled.len()
    );
}

#[test]
fn a_rejected_list_that_holds_itself_is_freed() {
    let _serial = SERIAL.lock().expect("no test panicked");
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
