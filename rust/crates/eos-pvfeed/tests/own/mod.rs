//! The messages of `pvfeed/homeassistant/update_data` this port words differently on
//! purpose, for the replays here and in eos-adapter.

/// The reference quotes the damaged entries, this port names position and kind.
pub const HOMEASSISTANT: [(&str, Option<&str>); 14] = [
    (
        "Skipping malformed forecast entry 'a': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 0 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'b': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 1 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'c': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 2 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry 'a': string indices must be integers, not 'str'",
        Some(
            "Skipping malformed forecast entry at index 0 (str of size 1): TypeError: string indices must be integers, not 'str'",
        ),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T06:15:00+02:00'}: 'watts'",
        Some("Skipping malformed forecast entry at index 1 (dict of size 1): KeyError: 'watts'"),
    ),
    (
        "Skipping malformed forecast entry {'watts': 3.0}: 'datetime'",
        Some("Skipping malformed forecast entry at index 2 (dict of size 1): KeyError: 'datetime'"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': 'garbage', 'watts': 4.0}: Date string garbage does not match any known formats.",
        Some("Skipping malformed forecast entry at index 3 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T06:45:00+02:00', 'watts': 'x'}: could not convert string to float: 'x'",
        Some("Skipping malformed forecast entry at index 5 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed forecast entry {'datetime': '2026-08-18T07:00:00+02:00', 'watts': None}: float() argument must be a string or a real number, not 'NoneType'",
        Some(
            "Skipping malformed forecast entry at index 6 (dict of size 2): TypeError: float() argument must be a string or a real number, not 'NoneType'",
        ),
    ),
    (
        "Skipping malformed forecast entry {'datetime': 1787033700.5, 'watts': [1]}: float() argument must be a string or a real number, not 'list'",
        Some("Skipping malformed forecast entry: 9 in this answer, the first 5 are named above."),
    ),
    (
        "Skipping malformed forecast entry {'datetime': [1], 'watts': 6.0}: Unsupported date input type: <class 'list'>",
        None,
    ),
    (
        "Skipping malformed forecast entry 'not an entry': string indices must be integers, not 'str'",
        None,
    ),
    (
        "Skipping malformed forecast entry 3: 'int' object is not subscriptable",
        None,
    ),
    (
        "Skipping malformed forecast entry {'datetime': 'x', 'watts': 1.0}: Date string x does not match any known formats.",
        Some("Skipping malformed forecast entry at index 0 (dict of size 2): ValueError"),
    ),
];
