//! Equality and hashing of `Timestamp` are those of the text, as for Python's `str`:
//! a timestamp read from the key `b"-UNBOUND_START"` equals the sentinel and is one
//! member of a set with it, while `is UNBOUND_START` still tells them apart.

use std::collections::HashSet;

use eos_database::timestamp::Timestamp;

#[test]
fn a_timestamp_of_a_sentinel_text_equals_the_sentinel() {
    for (key, sentinel) in [
        (&b"-UNBOUND_START"[..], Timestamp::Start),
        (&b"UNBOUND_END"[..], Timestamp::End),
    ] {
        let read = Timestamp::from_key(key).expect("a key of UTF-8 text");
        assert_eq!(read, sentinel);
        assert_eq!(Timestamp::at(sentinel.text()), sentinel);
        let set: HashSet<Timestamp> = [read.clone(), sentinel.clone()].into_iter().collect();
        assert_eq!(set.len(), 1);
        assert!(set.contains(&sentinel) && set.contains(&read));
        // Identity: only the sentinel itself `is UNBOUND_START` / `is UNBOUND_END`.
        assert!(!read.is_start() && !read.is_end());
        assert!(sentinel.is_start() || sentinel.is_end());
    }
    let other = Timestamp::from_key(b"2024-06-15T00:00:00+00:00").expect("a key");
    assert_ne!(other, Timestamp::Start);
    assert_ne!(Timestamp::Start, Timestamp::End);
    let set: HashSet<Timestamp> = [other, Timestamp::Start, Timestamp::End]
        .into_iter()
        .collect();
    assert_eq!(set.len(), 3);
}
