//! Which settings are secrets: `is_secret_key` of `server/rest/secrets.py`.
//!
//! The REST API (`eos-server`) masks the values of these settings, the log (`eos-logging`)
//! leaves them out of its messages.

/// `_SECRET_NAMES`.
const SECRET_NAMES: [&str; 10] = [
    "token",
    "access_token",
    "api_key",
    "apikey",
    "password",
    "passwd",
    "secret",
    "dsn",
    "sesskey",
    "eosdash_sesskey",
];

/// `_SECRET_SUFFIXES`.
const SECRET_SUFFIXES: [&str; 6] = [
    "_token",
    "_password",
    "_secret",
    "_api_key",
    "_apikey",
    "_sesskey",
];

/// `is_secret_key(name)`: whether a configuration key names a secret.
///
/// Rust's `to_lowercase` applies the full Unicode mappings and the final sigma as Python's
/// `str.lower()` does; the Unicode versions of the two can differ for characters added
/// after the older one.
#[must_use]
pub fn is_secret_key(name: &str) -> bool {
    let lowered = name.to_lowercase();
    SECRET_NAMES.contains(&lowered.as_str()) || SECRET_SUFFIXES.iter().any(|s| lowered.ends_with(s))
}
