//! `requests.structures.CaseInsensitiveDict`: headers in insertion order, looked up
//! without regard to the case of their names.

use eos_time::pystr;

/// Headers as `requests` keeps them (`CaseInsensitiveDict`).
///
/// The names keep the spelling of the last assignment and the position of the first:
/// `d["accept"] = "x"` over a default `Accept` writes `accept` in the third place. The
/// lower case of a name is Python's `str.lower` (`CaseInsensitiveDict` keys by it).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers {
    items: Vec<(String, String)>,
}

impl Headers {
    /// No headers.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The headers of `pairs`, assigned in order (`CaseInsensitiveDict(pairs)`).
    #[must_use]
    pub fn from_pairs<N: Into<String>, V: Into<String>>(
        pairs: impl IntoIterator<Item = (N, V)>,
    ) -> Self {
        let mut headers = Self::new();
        for (name, value) in pairs {
            headers.set(name.into(), value.into());
        }
        headers
    }

    fn position(&self, name: &str) -> Option<usize> {
        let key = pystr::lower(name);
        self.items
            .iter()
            .position(|(other, _)| pystr::lower(other) == key)
    }

    /// `d[name] = value`.
    pub fn set(&mut self, name: String, value: String) {
        match self.position(&name) {
            Some(index) => self.items[index] = (name, value),
            None => self.items.push((name, value)),
        }
    }

    /// `d.get(name)`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.position(name)
            .map(|index| self.items[index].1.as_str())
    }

    /// `name in d`.
    #[must_use]
    pub fn contains(&self, name: &str) -> bool {
        self.position(name).is_some()
    }

    /// `d.pop(name, None)`.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.position(name).map(|index| self.items.remove(index).1)
    }

    /// `d.items()`: the names in their last spelling, in the order of first assignment.
    #[must_use]
    pub fn items(&self) -> &[(String, String)] {
        &self.items
    }

    /// `len(d)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// `not d`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// `repr(d)`: `str(dict(d.items()))`, as the providers log `response.headers`.
    #[must_use]
    pub fn repr(&self) -> String {
        let parts: Vec<String> = self
            .items
            .iter()
            .map(|(name, value)| format!("{}: {}", pystr::repr(name), pystr::repr(value)))
            .collect();
        format!("{{{}}}", parts.join(", "))
    }
}

/// `requests.utils.default_headers()` of requests 2.34.2 with urllib3 2.8.0 (no brotli,
/// no zstandard in the reference environment): `User-Agent`, `Accept-Encoding`,
/// `Accept`, `Connection`.
#[must_use]
pub fn default_headers() -> Headers {
    Headers::from_pairs([
        ("User-Agent", "python-requests/2.34.2"),
        ("Accept-Encoding", "gzip, deflate"),
        ("Accept", "*/*"),
        ("Connection", "keep-alive"),
    ])
}
