//! `server/server.py`: `ServerCommonSettings` with its validators and the module functions
//! they call (`get_default_host`, `get_default_port`, `validate_ip_or_hostname`).
//!
//! Not ported, as they act on the process and the network rather than on settings:
//! `get_host_ip` (line 39), `_is_port_available` (98), `wait_for_port_free` (154),
//! `drop_root_privileges` (210) and `fix_data_directories_permissions` (310).
//!
//! The host lookup (`socket.gethostbyname`) and the user database (`pwd.getpwnam`) are
//! [`crate::runtime::HostLookup`] and [`crate::runtime::UserDatabase`] of the runtime.

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Int, PyErrorValue, Value, bytes_repr, int_of_whole_float};
use eos_time::pystr;
use num_bigint::BigInt;

use crate::configabc::{is_home_assistant_addon, settings_model};
use crate::ipaddress::ip_address;
use crate::urlparse::urlsplit;
use crate::{extra, raised_in_validator, runtime};

/// The module of the class.
pub const MODULE: &str = "akkudoktoreos.server.server";

/// `get_default_host()`.
#[must_use]
pub fn get_default_host() -> &'static str {
    "127.0.0.1"
}

/// `get_default_port()`.
#[must_use]
pub fn get_default_port() -> i64 {
    8503
}

/// An exception of the class `class` with the message `message`.
fn exception(class: &str, message: impl Into<String>) -> PyErrorValue {
    PyErrorValue {
        class: class.to_owned(),
        message: message.into(),
    }
}

/// The characters of `[A-Z\d-]` with `re.IGNORECASE` in Python's `re` for a str pattern:
/// ASCII letters, `-`, the decimal digits of Unicode (`\d` is `str.isdecimal`) and the four
/// letters whose case maps into `A-Z` (`İ` U+0130, `ı` U+0131, `ſ` U+017F, the Kelvin sign
/// U+212A).
#[must_use]
pub fn is_hostname_character(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '-'
        || pystr::decimal_value(c).is_some()
        || matches!(c, '\u{130}' | '\u{131}' | '\u{17F}' | '\u{212A}')
}

/// `hostname_regex.fullmatch(value)` of `validate_ip_or_hostname`:
/// `^(?=.{1,253}$)(?!-)[A-Z\d-]{1,63}(?<!-)(?:\.(?!-)[A-Z\d-]{1,63}(?<!-))*\.?$` with
/// `re.IGNORECASE`. The labels hold no `.`, so the pattern splits the text one way only:
/// 1 to 253 characters, one optional trailing dot, labels of 1 to 63 characters of the
/// class that neither start nor end with `-`.
#[must_use]
pub fn hostname_matches(value: &str) -> bool {
    let length = value.chars().count();
    if !(1..=253).contains(&length) {
        return false;
    }
    let name = value.strip_suffix('.').unwrap_or(value);
    name.split('.').all(|label| {
        let count = label.chars().count();
        (1..=63).contains(&count)
            && label.chars().all(is_hostname_character)
            && !label.starts_with('-')
            && !label.ends_with('-')
    })
}

/// `validate_ip_or_hostname(value)`: an IP address, or a host name of the pattern whose last
/// label is no number (that is a mistyped address, e.g. `192.0.2.300`). The name is not
/// resolved: an outage of the name service must not make the configuration invalid.
///
/// # Errors
///
/// `ValueError` (`Not a valid hostname: <value>`) beyond 253 characters or the pattern, and
/// for a number as last label.
pub fn validate_ip_or_hostname(value: &str) -> Result<String, PyErrorValue> {
    check_ip_or_hostname(value, value)?;
    Ok(value.to_owned())
}

/// [`validate_ip_or_hostname`] of a str or str subclass whose text is `value` and whose
/// `str()` is `shown` (`HostText.BAD` for a member of `class HostText(str, Enum)`).
/// `ipaddress.ip_address` parses `str(address)` (both address constructors), so a member
/// whose value is an address is no address; the length, the pattern and the last label take
/// the text.
fn check_ip_or_hostname(value: &str, shown: &str) -> Result<(), PyErrorValue> {
    if ip_address(shown).is_ok() {
        return Ok(());
    }
    let invalid = || exception("ValueError", format!("Not a valid hostname: {shown}"));
    // `value.rstrip(".").rpartition(".")[2].isdigit()`
    let last_label = value.trim_end_matches('.').rsplit('.').next().unwrap_or("");
    let is_number = !last_label.is_empty() && last_label.chars().all(pystr::is_digit);
    if value.chars().count() > 253 || !hostname_matches(value) || is_number {
        return Err(invalid());
    }
    Ok(())
}

/// `int(value)` of Python with base 10.
///
/// # Errors
///
/// `ValueError` of a text that is no int literal or beyond 4300 digits and of NaN,
/// `OverflowError` of an infinity, `TypeError` of a value of another type, the typed error
/// `Unported` for an object of an extension type.
pub fn py_int(value: &Value) -> Result<Int, PyErrorValue> {
    if let Some(text) = value.as_str_like() {
        return pystr::int(text)
            .map_err(|error| {
                if matches!(value, Value::Enum(_))
                    && error.message.starts_with("invalid literal for int()")
                {
                    // `%.200R` of the object: of a str enum member its own repr.
                    let repr: String = value.repr().chars().take(200).collect();
                    exception(
                        "ValueError",
                        format!("invalid literal for int() with base 10: {repr}"),
                    )
                } else {
                    exception(error.kind.name(), error.message)
                }
            })
            .and_then(to_int);
    }
    match value {
        Value::Bool(flag) => Ok(Int::from_big(BigInt::from(u8::from(*flag)))),
        Value::Int(int) => Ok(int.clone()),
        Value::Float(number) if number.is_nan() => Err(exception(
            "ValueError",
            "cannot convert float NaN to integer",
        )),
        Value::Float(number) if number.is_infinite() => Err(exception(
            "OverflowError",
            "cannot convert float infinity to integer",
        )),
        Value::Float(number) => Ok(int_of_whole_float(number.trunc())),
        Value::Bytes(bytes) => int_of_bytes(bytes),
        Value::Enum(member) if member.class.kind.is_int() => py_int(member.value()),
        Value::Ext(_) => Err(exception(
            "Unported",
            format!("int() of a {} object", value.type_name()),
        )),
        _ => Err(exception(
            "TypeError",
            format!(
                "int() argument must be a string, a bytes-like object or a real number, not \
                 '{}'",
                value.type_name()
            ),
        )),
    }
}

/// `int(bytes)`: `_PyLong_FromBytes`, which runs `PyLong_FromString` on the bytes as a C
/// string. That parser knows ASCII only: C-locale white space, a sign, digits with single
/// underscores, the limit of 4300 digits; a NUL ends the string, and the part before it is
/// parsed (and may exceed the limit) before the rest makes the literal invalid. A byte
/// beyond ASCII is junk wherever it stands. The message shows `%.200R` of the first 200
/// bytes: `repr(value[:200])[:200]`.
///
/// The parse is the one of a str (`pystr::int`) on the bytes with each byte beyond ASCII
/// replaced by `?`, which is junk to both parsers: a str would read the decimal digits and
/// white space of Unicode in UTF-8.
fn int_of_bytes(bytes: &[u8]) -> Result<Int, PyErrorValue> {
    let text: String = bytes
        .iter()
        .map(|&b| if b.is_ascii() { char::from(b) } else { '?' })
        .collect();
    pystr::int(&text)
        .map_err(|error| {
            if error.message.starts_with("invalid literal for int()") {
                let repr: String = bytes_repr(&bytes[..bytes.len().min(200)])
                    .chars()
                    .take(200)
                    .collect();
                exception(
                    "ValueError",
                    format!("invalid literal for int() with base 10: {repr}"),
                )
            } else {
                exception(error.kind.name(), error.message)
            }
        })
        .and_then(to_int)
}

/// The int of `eos-time` as an int of `eos-pydantic`.
fn to_int(big: eos_time::pyint::BigInt) -> Result<Int, PyErrorValue> {
    if let Some(small) = big.to_i128() {
        return Ok(Int::from_big(BigInt::from(small)));
    }
    BigInt::parse_bytes(big.to_string().as_bytes(), 10)
        .map(Int::from_big)
        .ok_or_else(|| exception("Unported", "an int beyond the conversion of eos-time"))
}

/// A port validator (`validate_server_port`, `validate_eosdash_port`): `None` is the
/// default; else `int(value)`, which must be the default in a Home Assistant add-on and
/// between 1024 and 49151.
fn validate_port(value: &Value, default_port: i64, name: &str) -> Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(Value::from(default_port));
    }
    let port = py_int(value).map_err(raised_in_validator)?.to_big();
    if is_home_assistant_addon() && port != BigInt::from(default_port) {
        return Err(FnError::Value(format!(
            "{name} port number `{default_port}` for Home Assistant add-on can not be changed."
        )));
    }
    if port < BigInt::from(1024) || port > BigInt::from(49151) {
        return Err(FnError::Value(format!(
            "{name} port number must be between 1024 and 49151."
        )));
    }
    Ok(Value::Int(Int::from_big(port)))
}

/// `validate_eosdash_public_url` (after): an absolute HTTP(S) base URL without user,
/// password, query, fragment, backslash, white space or control character, and a port
/// that is not 0; returned without trailing slashes.
fn validate_eosdash_public_url(value: &Value) -> Result<Value, FnError> {
    let Value::Str(text) = value else {
        return Ok(value.clone());
    };
    let parsed = urlsplit(text).map_err(FnError::Value)?;
    let refused = !matches!(parsed.scheme.as_str(), "http" | "https")
        || parsed.hostname().is_none()
        || parsed.username().is_some()
        || parsed.password().is_some()
        || !parsed.query.is_empty()
        || !parsed.fragment.is_empty()
        || text.contains(['?', '#', '\\'])
        || text
            .chars()
            .any(|c| pystr::is_space(c) || u32::from(c) < 32);
    if refused {
        return Err(FnError::Value(
            "EOSdash public URL must be an absolute HTTP(S) base URL.".to_owned(),
        ));
    }
    if parsed.port().map_err(FnError::Value)? == Some(0) {
        return Err(FnError::Value(
            "EOSdash public URL port must be positive.".to_owned(),
        ));
    }
    Ok(Value::from(text.trim_end_matches('/')))
}

/// `validate_mdns_host` (after): an IP address that other hosts can reach, in the form
/// `ipaddress` writes it, or `None`.
fn validate_mdns_host(value: &Value) -> Result<Value, FnError> {
    let Value::Str(text) = value else {
        return Ok(Value::None);
    };
    let Ok(address) = ip_address(text) else {
        return Err(FnError::Value(format!(
            "mDNS host must be an IP address: '{text}'."
        )));
    };
    if address.is_loopback()
        || address.is_unspecified()
        || address.is_link_local()
        || address.is_multicast()
    {
        return Err(FnError::Value(format!(
            "mDNS host must be reachable from other hosts: '{text}'."
        )));
    }
    Ok(Value::from(address.to_string()))
}

/// `validate_server_host` (before, `host` and `eosdash_host`): a str (also a str enum
/// member) must pass [`validate_ip_or_hostname`], whose message formats the object (a
/// member of a str mixin shows `Class.NAME`); other values pass on unchanged. The Node-RED
/// adapter settings check their host the same way.
///
/// # Errors
///
/// The `ValueError` of [`validate_ip_or_hostname`].
pub fn validate_server_host(value: &Value) -> Result<Value, FnError> {
    if let Some(text) = value.as_str_like() {
        let shown = value.try_str().map_err(raised_in_validator)?;
        check_ip_or_hostname(text, &shown).map_err(raised_in_validator)?;
    }
    Ok(value.clone())
}

/// `validate_user` (after): a user name must be in the user database.
fn validate_user(value: &Value) -> Result<Value, FnError> {
    let Some(name) = value.as_str_like() else {
        return Ok(value.clone());
    };
    match runtime::current().users.getpwnam(name) {
        Ok(()) => Ok(value.clone()),
        Err(error) if error.class == "KeyError" => {
            Err(FnError::Value(format!("User '{name}' does not exist.")))
        }
        Err(error) => Err(raised_in_validator(error)),
    }
}

/// `class ServerCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn server_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let default_port = get_default_port();
        settings_model("ServerCommonSettings", MODULE, "Server Configuration.")
            .field(
                "host",
                Type::Str,
                Field::default(get_default_host()).json_schema_extra(extra(
                    "EOS server IP address. Defaults to 127.0.0.1.",
                    Some(vec![Value::from("127.0.0.1"), Value::from("localhost")]),
                )),
            )
            .field(
                "port",
                Type::Int,
                Field::default(default_port).json_schema_extra(extra(
                    "EOS server IP port number. Defaults to 8503.",
                    Some(vec![Value::from(8503)]),
                )),
            )
            .field(
                "verbose",
                Type::optional(Type::Bool),
                Field::default(false).json_schema_extra(extra("Enable debug output", None)),
            )
            .field(
                "startup_eosdash",
                Type::optional(Type::Bool),
                Field::default(true).json_schema_extra(extra(
                    "EOS server to start EOSdash server. Defaults to True.",
                    None,
                )),
            )
            .field(
                "eosdash_host",
                Type::Str,
                Field::default(get_default_host()).json_schema_extra(extra(
                    "EOSdash server IP address. Defaults to EOS server IP address.",
                    Some(vec![Value::from("127.0.0.1"), Value::from("localhost")]),
                )),
            )
            .field(
                "eosdash_port",
                Type::Int,
                Field::default(default_port + 1).json_schema_extra(extra(
                    "EOSdash server IP port number. Defaults to 8504.",
                    Some(vec![Value::from(8504)]),
                )),
            )
            .field(
                "eosdash_public_url",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "Public EOSdash base URL for redirects and error-page links, including an \
                     optional proxy path prefix. Set this for reverse proxies or mapped ports; \
                     it does not change the bind address. Without it, direct access uses the \
                     request host and EOSdash port. Raw forwarded headers are not used.",
                    Some(vec![Value::from("https://energy.example.com/dashboard")]),
                )),
            )
            .field(
                "eosdash_supervise_interval_sec",
                Type::Int,
                Field::default(10).json_schema_extra(extra(
                    "Supervision interval for EOS server to supervise EOSdash [seconds].",
                    Some(vec![Value::from(10)]),
                )),
            )
            .field(
                "run_as_user",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "The name of the target user to switch to. If ``None`` (default), the \
                     current effective user is used and no privilege change is attempted.",
                    Some(vec![Value::None, Value::from("user")]),
                )),
            )
            .field(
                "mdns_enabled",
                Type::Bool,
                Field::default(true).json_schema_extra(extra(
                    "Announce the EOS server via mDNS/DNS-SD (Zeroconf) as \
                     `_akkudoktor-eos._tcp`, so clients such as Home Assistant find it. \
                     Defaults to True. A server that listens on a loopback address only (e.g. \
                     127.0.0.1 or localhost) is not announced unless `mdns_host` is set. A \
                     failing announcement is logged, retried and does not stop EOS. Changes of \
                     this setting, `mdns_host`, `host`, `port` and `eosdash_port` take effect \
                     after a restart of EOS.",
                    Some(vec![Value::Bool(true), Value::Bool(false)]),
                )),
            )
            .field(
                "mdns_host",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "IP address to announce via mDNS instead of the detected ones. Defaults to \
                     None: the addresses EOS listens on, the non-loopback IPv4 interface \
                     addresses for 0.0.0.0, the IPv6 ones for :: (EOS then accepts IPv6 only). \
                     EOS checks the detected addresses every 5 minutes and announces changes. \
                     Set it if clients reach EOS on another address than the detected ones, \
                     e.g. a local reverse proxy on the same port. The announced port is always \
                     `port`. Multicast still has to reach the network: a Docker bridge network \
                     does not forward it. Changes take effect after a restart of EOS.",
                    Some(vec![Value::None, Value::from("198.51.100.10")]),
                )),
            )
            .field(
                "reload",
                Type::optional(Type::Bool),
                Field::default(false).json_schema_extra(extra(
                    "Enable server auto-reload for debugging or development. Default is False. \
                     Monitors the package directory for changes and reloads the server.",
                    Some(vec![Value::Bool(true)]),
                )),
            )
            .field_validator(
                &["eosdash_public_url"],
                "validate_eosdash_public_url",
                FieldValidatorFn::After(Arc::new(|value, _| validate_eosdash_public_url(value))),
            )
            .field_validator(
                &["mdns_host"],
                "validate_mdns_host",
                FieldValidatorFn::After(Arc::new(|value, _| validate_mdns_host(value))),
            )
            .field_validator(
                &["host", "eosdash_host"],
                "validate_server_host",
                FieldValidatorFn::Before(Arc::new(|value, _| validate_server_host(value))),
            )
            .field_validator(
                &["port"],
                "validate_server_port",
                FieldValidatorFn::Before(Arc::new(move |value, _| {
                    validate_port(value, default_port, "Server")
                })),
            )
            .field_validator(
                &["eosdash_port"],
                "validate_eosdash_port",
                FieldValidatorFn::Before(Arc::new(move |value, _| {
                    validate_port(value, default_port + 1, "EOSdash")
                })),
            )
            .field_validator(
                &["run_as_user"],
                "validate_user",
                FieldValidatorFn::After(Arc::new(|value, _| validate_user(value))),
            )
            .build()
    })
}
