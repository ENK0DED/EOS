//! `akkudoktoreos/adapter/mqtt.py`: the MQTT adapter settings.

use std::sync::Arc;

use eos_commonsettings::ipaddress::is_ipv6_address;
use eos_commonsettings::runtime::idna_encode_ascii;
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_time::pystr;

use crate::base::{schema_extra, settings_base_model, str_list};

/// `DEFAULT_BASE_TOPIC`: the base topic of a single EOS instance; also the node ID of its
/// discovery topics.
pub const DEFAULT_BASE_TOPIC: &str = "eos";

/// A field `Field(default=None, ...)` with one example.
fn none_field(description: &str, example: impl Into<Value>) -> Field {
    Field::default(Value::None)
        .json_schema_extra(schema_extra(description, Some(vec![example.into()])))
}

/// `mqtt.py:MQTTAdapterCommonSettings`.
#[must_use]
pub fn mqtt_adapter_common_settings() -> Arc<ModelClass> {
    settings_base_model(
        "MQTTAdapterCommonSettings",
        "akkudoktoreos.adapter.mqtt",
        "Common settings for the MQTT adapter.",
    )
    .field(
        "host",
        Type::optional(Type::Str),
        none_field(
            "MQTT broker host name or IP address, without scheme and port. If unset, the \
             broker of the Home Assistant Supervisor MQTT service is used.",
            "core-mosquitto",
        ),
    )
    .field(
        "port",
        Type::optional(Type::Int),
        none_field(
            "MQTT broker port (default 1883). Ignored without 'host': the Supervisor \
             provides the port.",
            1883_i64,
        )
        .ge(1_i64)
        .le(65535_i64),
    )
    .field(
        "username",
        Type::optional(Type::Str),
        none_field(
            "MQTT username. Ignored without 'host': the Supervisor provides the login.",
            "mqtt_user",
        ),
    )
    .field(
        "password",
        Type::optional(Type::Str),
        none_field(
            "MQTT password. Ignored without 'host': the Supervisor provides the login.",
            "secret",
        ),
    )
    .field(
        "discovery_prefix",
        Type::Str,
        // No MQTT wildcards; no trailing "/": Home Assistant ignores "<prefix>//sensor/...".
        Field::default(Value::from("homeassistant"))
            .pattern(r"^[^#+]*[^#+/]$")
            .json_schema_extra(schema_extra(
                "Home Assistant MQTT discovery prefix.",
                Some(vec![Value::from("homeassistant")]),
            )),
    )
    .field(
        "base_topic",
        Type::Str,
        // No MQTT wildcards.
        Field::default(Value::from(DEFAULT_BASE_TOPIC))
            .pattern(r"^[^#+]+$")
            .json_schema_extra(schema_extra(
                "Base topic for state topics. It also sets the node ID of the Home Assistant \
                 discovery topics and the unique IDs, so EOS instances with different base \
                 topics on one broker get separate entities.",
                Some(vec![Value::from("eos")]),
            )),
    )
    .field(
        "homeassistant_discovery",
        Type::Bool,
        Field::default(Value::from(true)).json_schema_extra(schema_extra(
            "Publish Home Assistant MQTT discovery messages. While set, the Home Assistant \
             adapter does not write the entities published here through the Home Assistant \
             API, unless the broker is unreachable or refuses the login. Unset it for a \
             broker Home Assistant does not use.",
            Some(vec![Value::from(true)]),
        )),
    )
    .field(
        "solution_keys",
        Type::optional(Type::list(Type::Str)),
        none_field(
            "Optimization solution keys to publish, e.g. 'costs_amt'. If unset, all keys of \
             the solution are published (except 'date_time').",
            str_list(&["costs_amt", "grid_consumption_energy_wh"]),
        ),
    )
    .field(
        "device_ids",
        Type::optional(Type::list(Type::Str)),
        none_field(
            "Device (resource) IDs whose instructions are published. If unset, the \
             instructions of all devices are published.",
            str_list(&["battery1", "ev11"]),
        ),
    )
    .field_validator(
        &["host"],
        "validate_host",
        FieldValidatorFn::After(Arc::new(|value, _| {
            if let Value::Str(host) = value
                && !is_broker_host(host)
            {
                return Err(FnError::Value(format!(
                    "Not a valid MQTT broker host: '{host}'. Give only the host name or IP \
                     address, without scheme or path, and put the port into 'port'."
                )));
            }
            Ok(value.clone())
        })),
    )
    .build()
}

/// The checks of `mqtt.py:MQTTAdapterCommonSettings.validate_host`: no whitespace, no `/`, a
/// `:` only in an IPv6 address, else a name the codec idna encodes. No name is looked up.
fn is_broker_host(host: &str) -> bool {
    if host.chars().any(pystr::is_space) || host.contains('/') {
        return false;
    }
    if host.contains(':') {
        return is_ipv6_address(host);
    }
    idna_host(host).is_some()
}

/// `host.encode("idna")`: the ASCII form of a host name, `None` for the `UnicodeError`.
///
/// An ASCII name is itself. The labels of another name are lower-cased and written as
/// `xn--` with Punycode (RFC 3492). The codec also normalizes them (NFKC) and refuses the
/// characters Unicode 3.2 does not have; both are left out, so such a name is looked up as
/// written here instead of being refused by the settings.
#[must_use]
pub fn idna_host(host: &str) -> Option<String> {
    if host.is_ascii() {
        return idna_encode_ascii(host).ok().map(|()| host.to_owned());
    }
    // `encodings/idna.py:dots`
    let labels: Vec<&str> = host
        .split(['.', '\u{3002}', '\u{ff0e}', '\u{ff61}'])
        .collect();
    let last = labels.len() - 1;
    let mut encoded = Vec::with_capacity(labels.len());
    for (index, label) in labels.iter().enumerate() {
        if label.is_empty() && index == last {
            encoded.push(String::new());
            continue;
        }
        let label = if label.is_ascii() {
            (*label).to_owned()
        } else {
            format!("xn--{}", punycode(&label.to_lowercase())?)
        };
        if label.is_empty() || label.len() >= 64 {
            return None;
        }
        encoded.push(label);
    }
    Some(encoded.join("."))
}

/// Punycode of a label (RFC 3492, section 6.3); `None` on overflow.
fn punycode(label: &str) -> Option<String> {
    const BASE: u32 = 36;
    const T_MIN: u32 = 1;
    const T_MAX: u32 = 26;
    let digit = |value: u32| -> char {
        // 0..=25 is a..=z, 26..=35 is 0..=9.
        char::from_digit(if value < 26 { value + 10 } else { value - 26 }, BASE).unwrap_or('0')
    };
    let mut output: String = label.chars().filter(char::is_ascii).collect();
    let basic = u32::try_from(output.len()).ok()?;
    if basic > 0 {
        output.push('-');
    }
    let (mut code, mut delta, mut bias, mut handled) = (128_u32, 0_u32, 72_u32, basic);
    let total = u32::try_from(label.chars().count()).ok()?;
    while handled < total {
        let next = label.chars().map(u32::from).filter(|c| *c >= code).min()?;
        delta = delta.checked_add((next - code).checked_mul(handled + 1)?)?;
        code = next;
        for character in label.chars().map(u32::from) {
            if character < code {
                delta = delta.checked_add(1)?;
            }
            if character == code {
                let mut rest = delta;
                let mut k = BASE;
                loop {
                    let threshold = k.saturating_sub(bias).clamp(T_MIN, T_MAX);
                    if rest < threshold {
                        break;
                    }
                    output.push(digit(threshold + (rest - threshold) % (BASE - threshold)));
                    rest = (rest - threshold) / (BASE - threshold);
                    k += BASE;
                }
                output.push(digit(rest));
                delta = if handled == basic {
                    delta / 700
                } else {
                    delta / 2
                };
                delta += delta / (handled + 1);
                let mut steps = 0;
                while delta > ((BASE - T_MIN) * T_MAX) / 2 {
                    delta /= BASE - T_MIN;
                    steps += BASE;
                }
                bias = steps + (BASE - T_MIN + 1) * delta / (delta + 38);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        code += 1;
    }
    Some(output)
}

#[cfg(test)]
mod tests {
    use super::idna_host;

    /// The answers of `name.encode("idna")` in Python 3.13.
    #[test]
    fn names_beyond_ascii_are_encoded_as_python_does() {
        for (name, encoded) in [
            ("bücher.example", Some("xn--bcher-kva.example")),
            ("ÜBER", Some("xn--ber-goa")),
            ("münchen。local.", Some("xn--mnchen-3ya.local.")),
            ("пример.испытание", Some("xn--e1afmkfd.xn--80akhbyknj4f")),
            ("他们为什么不说中文", Some("xn--ihqwcrb4cv8a8dqg056pqjye")),
            ("ü..a", None),
            (".ü", None),
            ("mqtt.local", Some("mqtt.local")),
            ("a..b", None),
        ] {
            assert_eq!(idna_host(name).as_deref(), encoded, "{name}");
        }
        assert_eq!(idna_host(&"ü".repeat(200)), None);
    }
}
