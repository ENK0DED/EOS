//! `akkudoktoreos/adapter/mqtt.py`: the MQTT adapter settings.

use std::sync::Arc;

use eos_commonsettings::ipaddress::is_ipv6_address;
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_time::pystr;

use crate::base::{schema_extra, settings_base_model, str_list};
use crate::idna;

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
    idna::encode(host).is_ok()
}
