//! What `load_grid_interpolator` does not read ends with a typed error and never with a
//! panic, and the reader keeps its memory and its stack bounded for pickles that Python
//! itself cannot read to the end.

use eos_numeric::PyException;
use eos_scipy::gridinterpolator::{GridInterpolatorError, PickleError, load_grid_interpolator};

/// Returns the opcodes of a float.
fn float(value: f64) -> Vec<u8> {
    let mut opcodes = vec![b'G'];
    opcodes.extend(value.to_be_bytes());
    opcodes
}

/// Returns the pickle of the stand-in with a state of items given by their opcodes.
fn interpolator(items: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut pickled = b"\x80\x03cscipy.interpolate._rgi\nRegularGridInterpolator\n)\x81}(".to_vec();
    for (key, value) in items {
        pickled.push(0x8c);
        pickled.push(u8::try_from(key.len()).expect("a short key"));
        pickled.extend(key.as_bytes());
        pickled.extend(value);
    }
    pickled.extend(b"ub.");
    pickled
}

/// Returns the opcodes of a list of floats.
fn list(values: &[f64]) -> Vec<u8> {
    let mut opcodes = vec![b']', b'('];
    for &value in values {
        opcodes.extend(float(value));
    }
    opcodes.push(b'e');
    opcodes
}

/// Returns the opcodes of a tuple of two objects.
fn pair(first: &[u8], second: &[u8]) -> Vec<u8> {
    [first, second, &[0x86]].concat()
}

/// Returns the items of a linear table of 2 x 2 values with a fill value.
fn table(fill_value: Vec<u8>) -> Vec<(&'static str, Vec<u8>)> {
    let axis = list(&[0.0, 1.0]);
    vec![
        ("method", b"\x8c\x06linear".to_vec()),
        ("_grid", pair(&axis, &axis)),
        ("_values", pair(&axis, &axis)),
        ("fill_value", fill_value),
    ]
}

/// Asserts that a pickle ends with the typed error of what is not ported.
fn assert_not_ported(pickled: &[u8], what: &str) {
    match load_grid_interpolator(pickled) {
        Err(error @ GridInterpolatorError::Pickle(PickleError::Unsupported(_))) => {
            assert_eq!(error.class_name(), "NotImplementedError");
            let message = error.to_string();
            assert!(
                message.starts_with("Not ported: ") && message.contains(what),
                "{message}"
            );
            assert!(
                message.ends_with("The reference goes on there."),
                "{message}"
            );
        }
        other => panic!("{what}: {other:?}"),
    }
}

#[test]
fn a_table_of_nested_lists_loads() {
    let loaded = load_grid_interpolator(&interpolator(&table(float(7.25)))).expect("a table");
    assert_eq!(loaded.grid(), [&[0.0, 1.0][..], &[0.0, 1.0][..]]);
    assert_eq!(loaded.values().as_slice(), [0.0, 1.0, 0.0, 1.0]);
    assert_eq!(loaded.fill_value(), Some(7.25));
}

#[test]
fn the_opcodes_of_the_text_protocols_are_not_ported() {
    for (pickled, opcode) in [
        (&b"I5\n."[..], b'I'),
        (b"L5L\n.", b'L'),
        (b"F1.5\n.", b'F'),
        (b"S'ab'\n.", b'S'),
        (b"T\x02\x00\x00\x00ab.", b'T'),
        (b"U\x02ab.", b'U'),
        (b"Vab\n.", b'V'),
        (b"Np0\n.", b'p'),
        (b"g0\n.", b'g'),
        (b"(NNd.", b'd'),
        (b"(NNl.", b'l'),
        (b"(iscipy.interpolate\nRegularGridInterpolator\n.", b'i'),
        (b"(o.", b'o'),
        (b"\x80\x05N\x98.", 0x98),
    ] {
        assert_not_ported(pickled, &format!("the pickle opcode 0x{opcode:02x}"));
    }
}

#[test]
fn calls_and_states_of_other_forms_are_not_ported() {
    let asarray = b"cscipy.x\nasarray\n";
    let dtype = b"cnumpy\ndtype\n";
    let ndarray = b"cnumpy\nndarray\n";
    let reconstruct = b"cnumpy._core.multiarray\n_reconstruct\n";
    for (pickled, what) in [
        ([&asarray[..], b"K\x01\x85R."].concat(), "a call of asarray"),
        (
            [&ndarray[..], b"K\x01\x85R."].concat(),
            "a call of numpy.ndarray",
        ),
        ([&dtype[..], b"\x8c\x02O8\x85R."].concat(), "the dtype 'O8'"),
        (
            [&dtype[..], b"\x8c\x03xyz\x85R."].concat(),
            "the dtype 'xyz'",
        ),
        (
            [&dtype[..], b"\x8c\x02f8\x85R}b."].concat(),
            "a dtype state that is a dict",
        ),
        (
            // numpy.dtype('f8') is numpy's own object: the byte order > would change it.
            [
                &dtype[..],
                b"\x8c\x02f8\x85R(K\x03\x8c\x01>NNNJ\xff\xff\xff\xffJ\xff\xff\xff\xffK\x00tb.",
            ]
            .concat(),
            "a byte order set on a dtype that numpy.dtype did not copy",
        ),
        (
            [
                &reconstruct[..],
                b"(",
                &ndarray[..],
                b"G\x00\x00\x00\x00\x00\x00\x00\x00C\x01btR.",
            ]
            .concat(),
            "_reconstruct with a float as the shape",
        ),
        (b"N}b.".to_vec(), "BUILD of a NoneType"),
        (
            b"\x96\x00\x00\x00\x00\x00\x00\x00\x00K\x00Ns.".to_vec(),
            "SETITEM of a bytearray",
        ),
        (
            [&reconstruct[..], b"(", &ndarray[..], b"K\x00\x85C\x01btRK\x00Ns."].concat(),
            "SETITEM of a numpy.ndarray",
        ),
        (
            b"\x96\x00\x00\x00\x00\x00\x00\x00\x00Na.".to_vec(),
            "APPEND to a bytearray",
        ),
        (
            // numpy keeps any object as the metadata of a dtype
            [
                &dtype[..],
                b"\x8c\x02f8\x89\x88\x87R(K\x04\x8c\x01<NNNJ\xff\xff\xff\xffJ\xff\xff\xff\xffK\x00K\x05tb.",
            ]
            .concat(),
            "a dtype state with metadata that is a int",
        ),
    ] {
        assert_not_ported(&pickled, what);
    }
}

#[test]
fn an_array_without_a_state_that_has_elements_is_not_ported() {
    // numpy leaves the two numbers of `_reconstruct(ndarray, (2,), b'f8')` as they are
    // in memory.
    let array =
        b"cnumpy._core.multiarray\n_reconstruct\n(cnumpy\nndarray\nK\x02\x85C\x02f8tR".to_vec();
    let mut items = table(float(0.0));
    items[1].1 = pair(&array, &array);
    assert_not_ported(&interpolator(&items), "an array without a state");
}

#[test]
fn fill_values_on_which_the_backends_differ_are_not_ported() {
    // 2**64 and -2**63 - 1 as LONG1
    let above = [&[0x8a, 9][..], &[0; 8], &[1]].concat();
    let below = [&[0x8a, 9][..], &[0xff; 7], &[0x7f, 0xff]].concat();
    for (fill_value, what) in [
        (above, "an integer beyond 64 bits"),
        (below, "an integer beyond 64 bits"),
        (b"\x8c\x011".to_vec(), "a fill value that is a str"),
        // numpy assigns the items to the points outside: as many as there are, or one.
        (list(&[1.5, 2.5]), "a fill value that is a list of 2 items"),
        (b"](e".to_vec(), "a fill value that is a list of 0 items"),
        (
            b"N\x85".to_vec(),
            "a fill value that is a tuple of a NoneType",
        ),
        (
            pair(&float(1.0), &float(2.0)),
            "a fill value that is a tuple of 2 items",
        ),
    ] {
        assert_not_ported(&interpolator(&table(fill_value)), what);
    }
    // The grid is checked first, as the reference looks at the fill value only later.
    let mut items = table(b"\x8c\x011".to_vec());
    items[1].1 = list(&[0.0, 1.0, 2.0]);
    assert_eq!(
        load_grid_interpolator(&interpolator(&items)),
        Err(GridInterpolatorError::GridDimensions { dimensions: 3 })
    );
}

#[test]
fn values_of_other_items_and_a_grid_of_text_are_not_ported() {
    let array = b"cnumpy._core.multiarray\n_reconstruct\n(cnumpy\nndarray\nK\x00\x85C\x01btR\
                  (K\x01K\x04\x85cnumpy\ndtype\n(\x8c\x02f8\x89\x88tR(K\x03\x8c\x01<NNNJ\
                  \xff\xff\xff\xffJ\xff\xff\xff\xffK\x00tb\x89C\x20"
        .to_vec();
    let array = [&array[..], &[0; 32], b"tb"].concat();
    let text = |character: u8| vec![0x8c, 1, character];
    let three_rows = |row: Vec<u8>| [&b"]("[..], &row, b"q\x09h\x09h\x09e"].concat();
    // Python converts `[np.arange(4.)] * 3` and `[['1', '2', '3', '4']] * 3` (numpy parses
    // the strings).
    let mut items = table(float(0.0));
    items[1].1 = pair(&list(&[0.0, 1.0, 3.0]), &list(&[0.0, 2.0, 5.0, 6.0]));
    items[2].1 = three_rows(array);
    assert_not_ported(
        &interpolator(&items),
        "an array from a list with a numpy.ndarray",
    );
    let row = [
        &b"]("[..],
        &text(b'1'),
        &text(b'2'),
        &text(b'3'),
        &text(b'4'),
        b"e",
    ]
    .concat();
    items[2].1 = three_rows(row);
    assert_not_ported(&interpolator(&items), "an array from a list with a str");
    // `np.asarray('0', dtype=float)` parses the text.
    let mut items = table(float(0.0));
    items[1].1 = b"\x8c\x0201".to_vec();
    assert_not_ported(&interpolator(&items), "a grid that is a str of two items");
}

#[test]
fn methods_grids_and_rows_of_other_forms_are_not_ported() {
    // Python formats the float, the bytes and the list into its message.
    for method in [float(1.5), b"C\x01x".to_vec(), list(&[1.0, 2.0])] {
        let mut items = table(float(0.0));
        items[0].1 = method;
        assert_not_ported(
            &interpolator(&items),
            "a method that is neither a string nor an integer",
        );
    }
    // A dict of two items and a set of two items: Python takes the first two keys or
    // elements, the order of which the port does not keep.
    for (grid, what) in [
        (
            b"}(K\x00K\x01K\x02K\x03u".to_vec(),
            "a grid that is a dict of several items",
        ),
        (
            b"\x8f(K\x00K\x01\x90".to_vec(),
            "a grid that is a set of several items",
        ),
    ] {
        let mut items = table(float(0.0));
        items[1].1 = grid;
        assert_not_ported(&interpolator(&items), what);
    }
    // Rows of two lengths, and lists nested deeper than a table.
    let mut items = table(float(0.0));
    items[2].1 = pair(&list(&[0.0, 1.0]), &list(&[0.0]));
    assert_not_ported(
        &interpolator(&items),
        "an array from lists of several lengths or depths",
    );
    let row = pair(&list(&[0.0]), &list(&[1.0]));
    items[2].1 = pair(&row, &row);
    assert_not_ported(&interpolator(&items), "an array from a list with a list");
}

#[test]
fn a_lone_surrogate_in_a_message_is_escaped() {
    // `chr(0xd810)` as UTF-8 with `surrogatepass`. Python keeps it in the text of the
    // exception; a Rust string cannot hold it.
    let mut items = table(float(0.0));
    items[0].1 = b"\x8c\x05a\xed\xa0\x90b".to_vec();
    let error = load_grid_interpolator(&interpolator(&items)).expect_err("another method");
    assert_eq!(error.class_name(), "UnpicklingError");
    assert_eq!(
        error.to_string(),
        "Unsupported interpolation method a\\ud810b."
    );
    let pickled = b"\x80\x04\x8c\x03\xed\xa0\x90\x8c\x04x\xed\xbf\xbf\x93.";
    let error = load_grid_interpolator(pickled).expect_err("another object");
    assert_eq!(
        error.to_string(),
        "Unexpected object \\ud810.x\\udfff in grid interpolator."
    );
}

#[test]
fn a_table_of_as_many_elements_as_the_pickle_has_bytes_loads() {
    // A row of the integers 0 to 18 (memo 1) is both axes and each of the 19 rows of the
    // values: 361 elements. The limit is the length of the pickle, here padded after STOP
    // to 361 bytes and to one byte less.
    let mut row = b"](".to_vec();
    for value in 0..19_u8 {
        row.extend([b'K', value]);
    }
    row.extend(b"eq\x01");
    let mut values = b"](".to_vec();
    for _ in 0..19 {
        values.extend(b"h\x01");
    }
    values.push(b'e');
    let mut items = table(float(0.0));
    items[1].1 = [&row[..], b"h\x01\x86"].concat();
    items[2].1 = values;
    let pickled = interpolator(&items);
    assert!(pickled.len() < 360, "{} bytes", pickled.len());
    let mut padded = pickled.clone();
    padded.resize(361, 0);
    let loaded = load_grid_interpolator(&padded).expect("361 elements of 361 bytes");
    assert_eq!(loaded.values().shape(), [19, 19]);
    assert_eq!(loaded.values().as_slice()[360], 18.0);
    padded.truncate(360);
    assert_not_ported(&padded, "more elements than the pickle has bytes");
}

#[test]
fn a_table_that_names_one_row_often_is_not_materialised() {
    // 3000 rows that are all the same list of 3000 floats: nine million elements from a
    // pickle of 33 kB. Python builds them.
    let row: Vec<f64> = (0..3000_u16).map(f64::from).collect();
    // The row, memoized and taken from the stack again, then the list of its 3000 names.
    let mut values = list(&row);
    values.extend(b"q\x070](");
    for _ in 0..3000 {
        values.extend(b"h\x07");
    }
    values.extend(b"e");
    let mut items = table(float(0.0));
    items[2].1 = values;
    let pickled = interpolator(&items);
    assert!(pickled.len() < 40_000);
    assert_not_ported(&pickled, "more elements than the pickle has bytes");
}

#[test]
fn nested_containers_of_any_depth_do_not_overflow_the_stack() {
    // A tuple in a tuple, a million deep, as the key of a dict: hashing it recurses in
    // Python. Here the search for an unhashable item has no depth.
    let depth = 1_000_000;
    let mut pickled = vec![b'}', b'N'];
    pickled.extend(std::iter::repeat_n(0x85, depth));
    pickled.extend(b"Ns.");
    assert_eq!(
        load_grid_interpolator(&pickled),
        Err(GridInterpolatorError::NotAnInterpolator)
    );
    // The same with a list at the bottom, which cannot be hashed.
    let mut pickled = vec![b'}', b']'];
    pickled.extend(std::iter::repeat_n(0x85, depth));
    pickled.extend(b"Ns.");
    let error = load_grid_interpolator(&pickled).expect_err("a list in a key");
    assert_eq!(error.class_name(), "TypeError");
    assert_eq!(error.to_string(), "unhashable type: 'list'");
    // A million lists in each other are dropped without recursion.
    let mut pickled = vec![b']'; depth];
    pickled.extend(std::iter::repeat_n(b'a', depth - 1));
    pickled.push(b'.');
    assert_eq!(
        load_grid_interpolator(&pickled),
        Err(GridInterpolatorError::NotAnInterpolator)
    );
}

#[test]
fn a_tuple_shared_at_every_level_is_hashed_once() {
    // t0 = (None, None), t1 = (t0, t0), ... 60 levels: 2^60 paths to the bottom.
    let mut pickled = b"NN\x86".to_vec();
    for _ in 0..60 {
        pickled.extend(b"q\x00h\x00\x86");
    }
    pickled.extend(b"q\x00}h\x00Ns.");
    assert_eq!(
        load_grid_interpolator(&pickled),
        Err(GridInterpolatorError::NotAnInterpolator)
    );
}

#[test]
fn a_length_beyond_the_data_does_not_allocate() {
    // 2**40 bytes of BINBYTES8 and of BYTEARRAY8, a frame of 2**40 bytes, a string of
    // 2**32 - 1 bytes: Python allocates first (MemoryError where that fails).
    for pickled in [
        &b"\x8e\x00\x00\x00\x00\x00\x01\x00\x00"[..],
        b"\x96\x00\x00\x00\x00\x00\x01\x00\x00",
        b"\x80\x04\x95\x00\x00\x00\x00\x00\x01\x00\x00",
        b"X\xff\xff\xff\xff",
        b"\x8b\xff\xff\xff\x7f",
    ] {
        assert_eq!(
            load_grid_interpolator(pickled),
            Err(GridInterpolatorError::Pickle(PickleError::Truncated))
        );
    }
    // A memo index of 2**32 - 1 costs one entry (Python resizes its memo to it).
    assert_eq!(
        load_grid_interpolator(b"Nr\xff\xff\xff\xff."),
        Err(GridInterpolatorError::NotAnInterpolator)
    );
}
