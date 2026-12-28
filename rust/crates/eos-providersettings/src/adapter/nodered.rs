//! `akkudoktoreos/adapter/nodered.py`: the Node-RED adapter settings.

use std::sync::Arc;

use eos_commonsettings::server::validate_server_host;
use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;

use crate::base::schema_extra;
use crate::base::settings_base_model;

/// `server/server.py:get_default_host()`.
pub const DEFAULT_HOST: &str = "127.0.0.1";

/// `nodered.py:NodeREDAdapterCommonSettings`.
#[must_use]
pub fn node_red_adapter_common_settings() -> Arc<ModelClass> {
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
    // `if isinstance(value, str): value = validate_ip_or_hostname(value)`, as the hosts of
    // the server settings.
    .field_validator(
        &["host"],
        "validate_server_host",
        FieldValidatorFn::Before(Arc::new(|value, _| validate_server_host(value))),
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
