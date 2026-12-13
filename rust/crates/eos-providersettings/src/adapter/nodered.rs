//! `akkudoktoreos/adapter/nodered.py`: the Node-RED adapter settings, with the host test
//! of `server/server.py:validate_ip_or_hostname` they call.

use std::sync::Arc;

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_time::pystr;

use crate::base::schema_extra;
use crate::base::settings_base_model;
use crate::seams::HostResolver;

/// `server/server.py:get_default_host()`.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// `nodered.py:NodeREDAdapterCommonSettings`.
#[must_use]
pub fn node_red_adapter_common_settings(resolver: &Arc<dyn HostResolver>) -> Arc<ModelClass> {
    let resolver = Arc::clone(resolver);
    settings_base_model(
        "NodeREDAdapterCommonSettings",
        "akkudoktoreos.adapter.nodered",
        "Common settings for the NodeRED adapter.\n\nThe Node-RED adapter sends to HTTP IN \
         nodes.\n\nThis is the example flow:\n\n`[HTTP In <URL>] -> [Function (parse \
         payload)] -> [Debug] -> [HTTP Response]`\n\nThere are two URLs that are used:\n\n- \
         GET /eos/data_aquisition\n  The GET is issued before the optimization.\n- POST \
         /eos/control_dispatch\n  The POST is issued after the optimization.",
    )
    .field(
        "host",
        Type::optional(Type::Str),
        Field::default(Value::from(DEFAULT_HOST)).json_schema_extra(schema_extra(
            "Node-RED server IP address. Defaults to 127.0.0.1.",
            Some(vec![Value::from("127.0.0.1"), Value::from("localhost")]),
        )),
    )
    .field(
        "port",
        Type::optional(Type::Int),
        Field::default(Value::from(1880_i64)).json_schema_extra(schema_extra(
            "Node-RED server IP port number. Defaults to 1880.",
            Some(vec![Value::from(1880_i64)]),
        )),
    )
    // `if isinstance(value, str): value = validate_ip_or_hostname(value)`: every str, a
    // member of a str enum too, checked by its str and shown by `f"{value}"`; the function
    // returns its argument, so the input itself goes on to the validation of
    // `Optional[str]`.
    .field_validator(
        &["host"],
        "validate_server_host",
        FieldValidatorFn::Before(Arc::new(move |value, _| {
            if let Some(host) = value.as_str_like() {
                let shown = value.try_str().map_err(FnError::Other)?;
                validate_host(host, &shown, resolver.as_ref())?;
            }
            Ok(value.clone())
        })),
    )
    .field_validator(
        &["port"],
        "validate_server_port",
        FieldValidatorFn::After(Arc::new(|value, _| {
            if let Value::Int(port) = value
                && !port
                    .as_i64()
                    .is_some_and(|port| (1024..=49151).contains(&port))
            {
                return Err(FnError::Value(
                    "Server port number must be between 1024 and 49151.".into(),
                ));
            }
            Ok(value.clone())
        })),
    )
    .build()
}

/// `server/server.py:validate_ip_or_hostname(value)`: an IP address
/// (`ipaddress.ip_address`), or an RFC 1123 host name the resolver knows.
///
/// ```python
/// if len(value) > 253:
///     raise ValueError(f"Not a valid hostname: {value}")
/// hostname_regex = re.compile(
///     r"^(?=.{1,253}$)(?!-)[A-Z\d-]{1,63}(?<!-)" r"(?:\.(?!-)[A-Z\d-]{1,63}(?<!-))*\.?$",
///     re.IGNORECASE)
/// if not bool(hostname_regex.fullmatch(value)):
///     raise ValueError(f"Not a valid hostname: {value}")
/// ip = socket.gethostbyname(value)
/// if ip is None:
///     raise ValueError(f"Unknown host: {value}")
/// ```
///
/// # Errors
///
/// `FnError::Value` for a value that is no address and no host name, or that the
/// resolver answers with `None`; `FnError::Other` for the exception of the resolver
/// (`socket.gaierror` of an unknown name).
pub fn validate_ip_or_hostname(value: &str, resolver: &dyn HostResolver) -> Result<(), FnError> {
    validate_host(value, value, resolver)
}

/// [`validate_ip_or_hostname`] of a str `text` whose `f"{value}"` is `shown`: the checks
/// and the resolver take the str, the messages format the value as it was given (a member
/// of a `(str, Enum)` class is `Class.NAME`, of a `StrEnum` its value).
fn validate_host(text: &str, shown: &str, resolver: &dyn HostResolver) -> Result<(), FnError> {
    if is_ipv4_address(text) || is_ipv6_address(text) {
        return Ok(());
    }
    if text.chars().count() > 253 || !is_hostname(text) {
        return Err(FnError::Value(format!("Not a valid hostname: {shown}")));
    }
    match resolver.gethostbyname(text) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(FnError::Value(format!("Unknown host: {shown}"))),
        Err(error) => Err(FnError::Other(error)),
    }
}

/// A character of `[A-Z\d-]` under `re.IGNORECASE` in a str pattern: ASCII letters and
/// `-`, every Unicode decimal digit (`\d`), and the four characters whose case folds
/// onto an ASCII letter (`İ`, `ı`, `ſ`, the Kelvin sign).
fn is_label_char(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '-'
        || pystr::decimal_value(c).is_some()
        || matches!(c, '\u{130}' | '\u{131}' | '\u{17f}' | '\u{212a}')
}

/// The pattern of [`validate_ip_or_hostname`] for a value of at most 253 characters:
/// labels of 1 to 63 such characters that neither start nor end with `-`, separated by
/// `.`, with an optional final `.`. A line feed matches no part of it, so the `$` that
/// matches before a final line feed lets no more through under `fullmatch`.
fn is_hostname(value: &str) -> bool {
    let body = value.strip_suffix('.').unwrap_or(value);
    !body.is_empty()
        && body.split('.').all(|label| {
            let count = label.chars().count();
            (1..=63).contains(&count)
                && label.chars().all(is_label_char)
                && !label.starts_with('-')
                && !label.ends_with('-')
        })
}

/// `ipaddress.IPv4Address(value)` succeeds: four `.`-separated octets of one to three
/// ASCII digits, at most 255, without a leading zero (`_parse_octet`).
fn is_ipv4_address(value: &str) -> bool {
    if value.contains('/') {
        return false;
    }
    let octets: Vec<&str> = value.split('.').collect();
    octets.len() == 4
        && octets.iter().all(|octet| {
            !octet.is_empty()
                && octet.len() <= 3
                && octet.bytes().all(|b| b.is_ascii_digit())
                && (*octet == "0" || !octet.starts_with('0'))
                && octet.parse::<u16>().is_ok_and(|octet| octet <= 255)
        })
}

/// A hextet of `IPv6Address._parse_hextet`: one to four ASCII hex digits (`int("", 16)`
/// raises for none).
fn is_hextet(part: &str) -> bool {
    !part.is_empty() && part.len() <= 4 && part.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The number of hextets of an IPv6 address.
const HEXTET_COUNT: usize = 8;

/// `ipaddress.IPv6Address(value)` succeeds: no `/`, a non-empty scope id without `%`
/// after a `%` (`_split_scope_id`), then `_BaseV6._ip_int_from_string` of the address.
fn is_ipv6_address(value: &str) -> bool {
    if value.contains('/') {
        return false;
    }
    let address = match value.split_once('%') {
        Some((address, scope)) if !scope.is_empty() && !scope.contains('%') => address,
        Some(_) => return false,
        None => value,
    };
    if address.is_empty() || address.chars().count() > 45 {
        return false;
    }
    let max_parts = HEXTET_COUNT + 1;
    let mut parts: Vec<&str> = address.splitn(max_parts + 1, ':').collect();
    if parts.len() < 3 {
        return false;
    }
    if parts.last().is_some_and(|last| last.contains('.')) {
        if !parts.pop().is_some_and(is_ipv4_address) {
            return false;
        }
        // The two hextets of the IPv4 address, valid ones.
        parts.extend(["0", "0"]);
    }
    if parts.len() > max_parts {
        return false;
    }
    let count = parts.len();
    let mut skip_index = None;
    for (index, part) in parts.iter().enumerate().take(count - 1).skip(1) {
        if part.is_empty() {
            if skip_index.is_some() {
                return false;
            }
            skip_index = Some(index);
        }
    }
    let (mut parts_hi, mut parts_lo) = (count, 0);
    if let Some(skip_index) = skip_index {
        parts_hi = skip_index;
        parts_lo = count - skip_index - 1;
        if parts[0].is_empty() {
            parts_hi -= 1;
            if parts_hi > 0 {
                return false;
            }
        }
        if parts[count - 1].is_empty() {
            parts_lo -= 1;
            if parts_lo > 0 {
                return false;
            }
        }
        if parts_hi + parts_lo >= HEXTET_COUNT {
            return false;
        }
    } else if count != HEXTET_COUNT || parts[0].is_empty() || parts[count - 1].is_empty() {
        return false;
    }
    parts[..parts_hi].iter().all(|part| is_hextet(part))
        && parts[count - parts_lo..].iter().all(|part| is_hextet(part))
}
