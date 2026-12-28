//! The address a message may name: scheme, host and port of a URL, nothing else of it.

use std::fmt;

/// Scheme, host and port of a URL. A login, a path, a query and a fragment can hold a
/// secret, so an address has none, and a URL whose host is in doubt has no address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address<'a> {
    scheme: &'a str,
    /// The host as it is written, an IPv6 address in its brackets.
    pub host: &'a str,
    port: Option<&'a str>,
}

impl<'a> Address<'a> {
    /// The address of `url`, which reaches to the end of the text.
    #[must_use]
    pub fn of(url: &'a str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let (authority, tail) =
            rest.split_at(rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len()));
        let (login, server) = authority
            .rsplit_once('@')
            .map_or((false, authority), |(_, server)| (true, server));
        // A login with a slash: nothing tells the host from the password.
        let path = tail.split(['?', '#']).next().unwrap_or(tail);
        if path.contains('@') || login && tail.contains('@') {
            return None;
        }
        let (host, port) = match server.rsplit_once(':') {
            Some((host, port)) if !port.contains(']') => (host, Some(port)),
            _ => (server, None),
        };
        let inside = |c: char| c.is_alphanumeric() || "._-%".contains(c);
        let known = match host.strip_prefix('[') {
            Some(ip) => ip
                .strip_suffix(']')
                .is_some_and(|ip| ip.chars().all(|c| c == ':' || inside(c))),
            None => !host.is_empty() && host.chars().all(inside),
        };
        let port_known =
            port.is_none_or(|port| port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit()));
        (known && port_known).then_some(Self { scheme, host, port })
    }
}

impl fmt::Display for Address<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", self.scheme, self.host)?;
        match self.port {
            Some(port) => write!(f, ":{port}"),
            None => Ok(()),
        }
    }
}

/// How a message names the server of `url`.
#[must_use]
pub fn address(url: &str) -> String {
    Address::of(url).map_or_else(
        || "an address that cannot be read".to_owned(),
        |address| address.to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_scheme_host_and_port() {
        for (url, shown) in [
            ("https://a.example/v1?key=x#y", "https://a.example"),
            ("http://ken:p@ss@a.example:80/x", "http://a.example:80"),
            ("mqtt://[fd00::5]:1883", "mqtt://[fd00::5]:1883"),
            ("http://[fd00::5%25eth0]/x", "http://[fd00::5%25eth0]"),
            ("http://a.example/ken's path", "http://a.example"),
            ("http://a.example/p?mail=a@b.c", "http://a.example"),
            ("http://müller.example", "http://müller.example"),
        ] {
            assert_eq!(address(url), shown);
        }
        for url in [
            "a.example/x",
            "http://",
            "http://ken:pa/ss@a.example",
            "http://ken:pa?ss@a.example",
            "http://a b/x",
            "http://a.example:secret/x",
            "http://a.example'/x",
        ] {
            assert_eq!(Address::of(url), None, "{url}");
        }
    }
}
