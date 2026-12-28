//! `akkudoktoreos/adapter/adapter.py`: the adapter settings.

use std::sync::Arc;

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;

use crate::base::{factory_model, schema_extra, settings_base_model, str_list};
use crate::seams::AdapterProviderIds;

/// The ids of the adapters as the Python list they are in the reference.
fn ids_value(provider_ids: &dyn AdapterProviderIds) -> Value {
    Value::List(
        provider_ids
            .adapter_provider_ids()
            .into_iter()
            .map(Value::Str)
            .collect(),
    )
}

/// `adapter.py:AdapterCommonSettings`.
#[must_use]
pub fn adapter_common_settings(
    provider_ids: &Arc<dyn AdapterProviderIds>,
    homeassistant: &Arc<ModelClass>,
    nodered: &Arc<ModelClass>,
    mqtt: &Arc<ModelClass>,
) -> Arc<ModelClass> {
    let (validator_ids, computed_ids) = (Arc::clone(provider_ids), Arc::clone(provider_ids));
    settings_base_model(
        "AdapterCommonSettings",
        "akkudoktoreos.adapter.adapter",
        "Adapter Configuration.",
    )
    .field(
        "provider",
        Type::optional(Type::list(Type::Str)),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "List of adapter provider id(s) of provider(s) to be used.",
            Some(vec![
                str_list(&["HomeAssistant"]),
                str_list(&["HomeAssistant", "NodeRED"]),
                str_list(&["HomeAssistant", "MQTT"]),
            ]),
        )),
    )
    .field(
        "homeassistant",
        Type::Model(Arc::clone(homeassistant)),
        factory_model(homeassistant)
            .json_schema_extra(schema_extra("Home Assistant adapter settings.", None)),
    )
    .field(
        "nodered",
        Type::Model(Arc::clone(nodered)),
        factory_model(nodered).json_schema_extra(schema_extra("NodeRED adapter settings.", None)),
    )
    .field(
        "mqtt",
        Type::Model(Arc::clone(mqtt)),
        factory_model(mqtt).json_schema_extra(schema_extra("MQTT adapter settings.", None)),
    )
    // ```python
    // for provider_id in value:
    //     if provider_id not in adapter_provider_ids:
    //         raise ValueError(f"Provider '{value}' is not a valid adapter provider: "
    //                          f"{adapter_provider_ids}.")
    // ```
    // The message shows the whole list `value`, not the unknown id.
    .field_validator(
        &["provider"],
        "validate_provider",
        FieldValidatorFn::After(Arc::new(move |value, _| {
            let Value::List(provider) = value else {
                return Ok(value.clone());
            };
            let ids = validator_ids.adapter_provider_ids();
            let known = |id: &Value| matches!(id, Value::Str(id) if ids.contains(id));
            if provider.iter().all(known) {
                return Ok(value.clone());
            }
            Err(FnError::Value(format!(
                "Provider '{}' is not a valid adapter provider: {}.",
                value.repr(),
                ids_value(validator_ids.as_ref()).repr()
            )))
        })),
    )
    .computed_field(
        "providers",
        Type::list(Type::Str),
        Some("Available adapter provider ids."),
        move |_| ids_value(computed_ids.as_ref()),
    )
    .build()
}
