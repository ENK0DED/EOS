//! `ipaddress.ip_address` of CPython 3.13 (`Lib/ipaddress.py`) for a str: whether the text
//! is an IPv4 or an IPv6 address, as the settings of the server ask it.
//!
//! The parsing follows `IPv4Address._ip_int_from_string` and `_parse_octet`,
//! `IPv6Address._split_scope_id`, `_ip_int_from_string` and `_parse_hextet` rule by rule;
//! the address objects themselves (their int, their text forms) are not ported, as no
//! caller of this crate uses them. Only the message of `ip_address` is reproduced: the
//! messages of `AddressValueError` that it catches do not reach a caller.

/// The version of the address `ip_address(text)` returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpVersion {
    /// An `IPv4Address`.
    V4,
    /// An `IPv6Address`.
    V6,
}

/// `ipaddress.ip_address(text)`: the version of the address.
///
/// # Errors
///
/// `ValueError`'s message `'<text>' does not appear to be an IPv4 or IPv6 address` (with
/// the `repr` of the text) where neither class takes the text.
pub fn ip_address(text: &str) -> Result<IpVersion, String> {
    if is_ipv4_address(text) {
        return Ok(IpVersion::V4);
    }
    if is_ipv6_address(text) {
        return Ok(IpVersion::V6);
    }
    Err(format!(
        "{} does not appear to be an IPv4 or IPv6 address",
        eos_time::pystr::repr(text)
    ))
}

/// `IPv4Address(text)` does not raise.
#[must_use]
pub fn is_ipv4_address(text: &str) -> bool {
    !text.contains('/') && ipv4_int(text).is_some()
}

/// `IPv4Address._ip_int_from_string(text)`: four octets separated by dots.
fn ipv4_int(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let octets: Vec<&str> = text.split('.').collect();
    if octets.len() != 4 {
        return None;
    }
    let mut value: u32 = 0;
    for octet in octets {
        value = (value << 8) | u32::from(parse_octet(octet)?);
    }
    Some(value)
}

/// `_parse_octet`: one to three ASCII digits, without a leading zero (except `0`), at
/// most 255.
fn parse_octet(octet: &str) -> Option<u8> {
    if octet.is_empty() || !octet.bytes().all(|b| b.is_ascii_digit()) || octet.len() > 3 {
        return None;
    }
    if octet != "0" && octet.starts_with('0') {
        return None;
    }
    octet.parse::<u8>().ok()
}

/// `IPv6Address(text)` does not raise.
#[must_use]
pub fn is_ipv6_address(text: &str) -> bool {
    if text.contains('/') {
        return false;
    }
    // `_split_scope_id`: the zone after the first `%` must be non-empty and hold no `%`.
    let address = match text.split_once('%') {
        Some((address, scope)) => {
            if scope.is_empty() || scope.contains('%') {
                return false;
            }
            address
        }
        None => text,
    };
    is_ipv6_int(address)
}

/// The number of 16-bit groups of an IPv6 address (`_HEXTET_COUNT`).
const HEXTET_COUNT: usize = 8;

/// `IPv6Address._ip_int_from_string(text)` does not raise.
fn is_ipv6_int(text: &str) -> bool {
    if text.is_empty() || text.chars().count() > 45 {
        return false;
    }
    let max_parts = HEXTET_COUNT + 1;
    // `split(':', maxsplit=9)`: at most ten parts, the last one keeps further colons.
    let mut parts: Vec<String> = text.splitn(max_parts + 1, ':').map(str::to_owned).collect();
    if parts.len() < 3 {
        return false;
    }
    if parts.last().is_some_and(|last| last.contains('.')) {
        let Some(last) = parts.pop() else {
            return false;
        };
        if last.contains('/') {
            return false;
        }
        let Some(ipv4) = ipv4_int(&last) else {
            return false;
        };
        parts.push(format!("{:x}", (ipv4 >> 16) & 0xFFFF));
        parts.push(format!("{:x}", ipv4 & 0xFFFF));
    }
    if parts.len() > max_parts {
        return false;
    }
    let mut skip_index = None;
    for (i, part) in parts.iter().enumerate().take(parts.len() - 1).skip(1) {
        if part.is_empty() {
            if skip_index.is_some() {
                return false;
            }
            skip_index = Some(i);
        }
    }
    let (parts_hi, parts_lo) = if let Some(skip) = skip_index {
        let mut parts_hi = skip;
        let mut parts_lo = parts.len() - skip - 1;
        if parts[0].is_empty() {
            parts_hi -= 1;
            if parts_hi != 0 {
                return false;
            }
        }
        if parts[parts.len() - 1].is_empty() {
            parts_lo -= 1;
            if parts_lo != 0 {
                return false;
            }
        }
        if HEXTET_COUNT < parts_hi + parts_lo + 1 {
            return false;
        }
        (parts_hi, parts_lo)
    } else {
        if parts.len() != HEXTET_COUNT || parts[0].is_empty() || parts[HEXTET_COUNT - 1].is_empty()
        {
            return false;
        }
        (parts.len(), 0)
    };
    let low = &parts[parts.len() - parts_lo..];
    parts[..parts_hi]
        .iter()
        .chain(low)
        .all(|part| is_hextet(part))
}

/// `_parse_hextet` does not raise: one to four ASCII hex digits.
fn is_hextet(part: &str) -> bool {
    !part.is_empty() && part.len() <= 4 && part.bytes().all(|b| b.is_ascii_hexdigit())
}
