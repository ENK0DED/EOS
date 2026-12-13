//! `describe` of the targets (`parity/targets/pydanticmodels.py:describe_class`): what
//! `model_fields`, `model_computed_fields` and the decorators state, from a declaration.

use eos_parity::Value as Golden;
use eos_pydantic::schema::{
    Config, Default, Extra, Field, FieldValidatorFn, Meta, ModelClass, ModelValidatorFn, Type,
    ValidationAlias,
};
use eos_pydantic::value::Value;

use super::encode;

fn optional_str(text: Option<&String>) -> Golden {
    text.map_or(Golden::Null, |text| Golden::Str(text.clone()))
}

fn optional_value(value: Option<&Value>) -> Golden {
    value.map_or(Golden::Null, encode)
}

/// What `describe` of the target records, from a declaration.
pub fn description(class: &ModelClass) -> Golden {
    let fields = class
        .fields
        .iter()
        .map(|field| {
            let info = &field.field;
            let (required, default, factory, factory_name) = match &info.default {
                Default::Required => (true, Golden::Null, Golden::Null, Golden::Null),
                Default::Value(value) => (false, encode(value), Golden::Null, Golden::Null),
                Default::Factory(func, name) => (
                    false,
                    Golden::Null,
                    encode(&func().expect("the factories of EOS do not raise here")),
                    Golden::Str(name.clone()),
                ),
            };
            let validation_alias = info.effective_validation_alias();
            Golden::map([
                ("name", Golden::Str(field.name.clone())),
                ("required", Golden::Bool(required)),
                ("default", default),
                ("factory", factory),
                ("factory_name", factory_name),
                ("alias", optional_str(info.alias.as_ref())),
                (
                    "validation_alias",
                    Golden::List(
                        validation_alias
                            .iter()
                            .flat_map(ValidationAlias::paths)
                            .map(|path| Golden::Str(path.first))
                            .collect(),
                    ),
                ),
                (
                    "validation_alias_repr",
                    Golden::Str(
                        validation_alias
                            .as_ref()
                            .map_or_else(|| "None".to_owned(), ValidationAlias::repr),
                    ),
                ),
                (
                    "serialization_alias",
                    optional_str(info.serialization_alias.as_ref().or(info.alias.as_ref())),
                ),
                ("title", optional_str(info.title.as_ref())),
                ("description", optional_str(info.description.as_ref())),
                ("examples", optional_value(info.examples.as_ref())),
                ("deprecated", optional_str(info.deprecated.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(info.json_schema_extra.as_ref()),
                ),
                ("exclude", Golden::Bool(info.exclude)),
                ("frozen", Golden::Bool(info.frozen)),
                ("repr", Golden::Bool(info.repr)),
                (
                    "annotation",
                    Golden::Str(annotation_text(bare_annotation(&field.annotation))),
                ),
                (
                    "metadata",
                    Golden::List(
                        field_metadata(&field.annotation, info)
                            .into_iter()
                            .map(Golden::Str)
                            .collect(),
                    ),
                ),
                ("discriminator", optional_str(info.discriminator.as_ref())),
                (
                    "validate_default",
                    info.validate_default.map_or(Golden::Null, Golden::Bool),
                ),
            ])
        })
        .collect();
    let computed = class
        .computed
        .iter()
        .map(|computed| {
            Golden::map([
                ("name", Golden::Str(computed.name.clone())),
                (
                    "return_type",
                    Golden::Str(annotation_text(&computed.return_type)),
                ),
                ("alias", optional_str(computed.alias.as_ref())),
                (
                    "alias_priority",
                    computed
                        .alias
                        .as_ref()
                        .map_or(Golden::Null, |_| Golden::Int(2)),
                ),
                ("title", optional_str(computed.title.as_ref())),
                ("description", optional_str(computed.description.as_ref())),
                ("examples", optional_value(computed.examples.as_ref())),
                ("deprecated", optional_str(computed.deprecated.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(computed.json_schema_extra.as_ref()),
                ),
                ("repr", Golden::Bool(computed.repr)),
            ])
        })
        .collect();
    let defaults = Config::default();
    let config = &class.config;
    let mut entries: Vec<(&str, Golden)> = Vec::new();
    if config.extra != defaults.extra {
        let extra = match config.extra {
            Extra::Forbid => "forbid",
            Extra::Allow => "allow",
            Extra::Ignore => "ignore",
        };
        entries.push(("extra", Golden::Str(extra.into())));
    }
    for (key, value, default) in [
        ("frozen", config.frozen, defaults.frozen),
        (
            "validate_assignment",
            config.validate_assignment,
            defaults.validate_assignment,
        ),
        (
            "populate_by_name",
            config.populate_by_name,
            defaults.populate_by_name,
        ),
        (
            "validate_by_alias",
            config.validate_by_alias.unwrap_or(true),
            true,
        ),
        (
            "validate_by_name",
            config.validate_by_name.unwrap_or(false),
            false,
        ),
        (
            "use_enum_values",
            config.use_enum_values,
            defaults.use_enum_values,
        ),
        (
            "arbitrary_types_allowed",
            config.arbitrary_types_allowed,
            defaults.arbitrary_types_allowed,
        ),
        (
            "allow_inf_nan",
            config.allow_inf_nan,
            defaults.allow_inf_nan,
        ),
        ("strict", config.strict, defaults.strict),
        (
            "validate_default",
            config.validate_default,
            defaults.validate_default,
        ),
    ] {
        if value != default {
            entries.push((key, Golden::Bool(value)));
        }
    }
    let names = |fields: &[String]| Golden::List(fields.iter().cloned().map(Golden::Str).collect());
    let field_validators = class
        .field_validators
        .iter()
        .map(|validator| {
            let mode = match validator.func {
                FieldValidatorFn::Before(_) => "before",
                FieldValidatorFn::After(_) => "after",
                FieldValidatorFn::Wrap(_) => "wrap",
                FieldValidatorFn::Plain(_) => "plain",
            };
            Golden::map([
                ("name", Golden::Str(validator.name.clone())),
                ("fields", names(&validator.fields)),
                ("mode", Golden::Str(mode.into())),
            ])
        })
        .collect();
    let model_validators = class
        .model_validators
        .iter()
        .map(|validator| {
            let mode = match validator.func {
                ModelValidatorFn::Before(_) => "before",
                ModelValidatorFn::After(_) | ModelValidatorFn::AfterInPlace(_) => "after",
                ModelValidatorFn::Wrap(_) => "wrap",
            };
            Golden::map([
                ("name", Golden::Str(validator.name.clone())),
                ("mode", Golden::Str(mode.into())),
            ])
        })
        .collect();
    let field_serializers = class
        .field_serializers
        .iter()
        .map(|serializer| {
            Golden::map([
                ("name", Golden::Str(serializer.name.clone())),
                ("fields", names(&serializer.fields)),
                ("mode", Golden::Str("plain".into())),
                (
                    "return_type",
                    serializer
                        .return_type
                        .as_ref()
                        .map_or(Golden::Null, |t| Golden::Str(annotation_text(t))),
                ),
            ])
        })
        .collect();
    Golden::map([
        ("fields", Golden::List(fields)),
        ("computed", Golden::List(computed)),
        ("config", Golden::map(entries)),
        ("field_validators", Golden::List(field_validators)),
        ("model_validators", Golden::List(model_validators)),
        ("field_serializers", Golden::List(field_serializers)),
    ])
}

/// `Type::text`, with a union of one type and `None` as `Optional[...]` (as the recorder
/// writes Python's annotations).
fn annotation_text(annotation: &Type) -> String {
    let texts = |types: &[Type]| {
        types
            .iter()
            .map(annotation_text)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match annotation {
        Type::Optional(inner) => format!("Optional[{}]", annotation_text(inner)),
        Type::Union(members)
            if members.len() == 2 && members.iter().any(|m| matches!(m, Type::None)) =>
        {
            let inner = members
                .iter()
                .find(|m| !matches!(m, Type::None))
                .unwrap_or(&Type::None);
            format!("Optional[{}]", annotation_text(inner))
        }
        Type::Union(members) => format!("Union[{}]", texts(members)),
        Type::List(inner) => format!("list[{}]", annotation_text(inner)),
        Type::Set(inner) => format!("set[{}]", annotation_text(inner)),
        Type::Tuple(items) => format!("tuple[{}]", texts(items)),
        Type::TupleOf(inner) => format!("tuple[{}, ...]", annotation_text(inner)),
        Type::Dict(key, value) => {
            format!("dict[{}, {}]", annotation_text(key), annotation_text(value))
        }
        Type::Annotated(inner, metadata) => format!(
            "Annotated[{}, {}]",
            annotation_text(inner),
            metadata
                .iter()
                .map(Meta::text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.text(),
    }
}

/// `FieldInfo.annotation` without its outer `Annotated`, whose metadata pydantic moves
/// into `FieldInfo.metadata`.
fn bare_annotation(annotation: &Type) -> &Type {
    match annotation {
        Type::Annotated(inner, _) => bare_annotation(inner),
        Type::StrictBool => &Type::Bool,
        other => other,
    }
}

/// `FieldInfo.metadata`: the metadata of `Field(...)`, then the outer `Annotated`'s, as the
/// texts of the recorder.
fn field_metadata(annotation: &Type, info: &Field) -> Vec<String> {
    let mut outer = Vec::new();
    let mut current = annotation;
    while let Type::Annotated(inner, metadata) = current {
        outer.splice(0..0, metadata.iter().cloned());
        current = inner;
    }
    // `StrictBool` is `Annotated[bool, Strict()]`.
    if matches!(current, Type::StrictBool) {
        outer.insert(0, Meta::Strict(true));
    }
    info.all_metadata()
        .iter()
        .chain(outer.iter())
        .flat_map(|meta| {
            // `Meta::General` holds `_PydanticGeneralMetadata` and `AllowInfNan` together.
            let text = meta.text();
            match text.split_once(", AllowInfNan(") {
                Some((general, allow)) => vec![general.to_owned(), format!("AllowInfNan({allow}")],
                None => vec![text],
            }
        })
        .collect()
}
