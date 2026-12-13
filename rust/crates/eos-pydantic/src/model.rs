//! Models: `model_validate`, `model_validate_json`, assignment, `model_construct`,
//! `model_copy`, `repr` and `str` (pydantic 2.14.4 `main.py`; pydantic-core 2.50.5
//! `validators/model.rs` and `validators/model_fields.rs`).

use std::sync::Arc;

use crate::errors::{
    ErrorKind, InputType, LineError, LocItem, ValError, ValResult, ValidationError,
};
use crate::json::{JsonValue, parse};
use crate::schema::{Default, Extra, ModelClass, ModelField, ModelValidatorFn, Revalidate};
use crate::validate::{Exactness, Handler, Input, State, json_to_value, validate};
use crate::value::{Dict, ModelInstance, PyErrorValue, Value};

/// What a call on a model raises.
#[derive(Debug, Clone)]
pub enum Error {
    /// A `ValidationError`.
    Validation(ValidationError),
    /// Another exception: one a validator function raised, or `ValueError` of an assignment
    /// to an unknown field.
    Raised(PyErrorValue),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Validation(error) => write!(f, "{error}"),
            Self::Raised(error) => write!(f, "{}", error.message),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn into_error(error: ValError, title: &str, input_type: InputType) -> Error {
    match error {
        ValError::Lines(errors) => Error::Validation(ValidationError {
            title: title.to_owned(),
            input_type,
            errors,
        }),
        ValError::Raised(raised) => Error::Raised(raised),
    }
}

/// The keywords of `model_validate` and `model_validate_json`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidateOptions {
    /// `strict`: overrides the schema where set.
    pub strict: Option<bool>,
    /// `extra`: overrides `extra` of the config of every model the call validates.
    pub extra: Option<Extra>,
}

impl ValidateOptions {
    pub(crate) fn state(self) -> State {
        State {
            strict: self.strict,
            extra: self.extra,
            ..State::default()
        }
    }
}

/// `Model.model_validate(data, strict=strict)`.
///
/// # Errors
///
/// The `ValidationError` of invalid data, or an exception of a validator function.
pub fn model_validate(
    class: &Arc<ModelClass>,
    data: &Value,
    strict: Option<bool>,
) -> Result<Value, Error> {
    model_validate_with(
        class,
        data,
        ValidateOptions {
            strict,
            ..ValidateOptions::default()
        },
    )
}

/// `Model.model_validate(data, strict=..., extra=...)`.
///
/// # Errors
///
/// The `ValidationError` of invalid data, or an exception of a validator function.
pub fn model_validate_with(
    class: &Arc<ModelClass>,
    data: &Value,
    options: ValidateOptions,
) -> Result<Value, Error> {
    let mut state = options.state();
    validate_model(class, Input::Py(data), &mut state)
        .map_err(|e| into_error(e, &class.name, InputType::Python))
}

/// `Model.model_validate_json(text, strict=strict)`.
///
/// # Errors
///
/// The `ValidationError` of invalid JSON or data, or an exception of a validator function.
pub fn model_validate_json(
    class: &Arc<ModelClass>,
    text: &str,
    strict: Option<bool>,
) -> Result<Value, Error> {
    model_validate_json_with(
        class,
        text,
        ValidateOptions {
            strict,
            ..ValidateOptions::default()
        },
    )
}

/// `Model.model_validate_json(text, strict=..., extra=...)`.
///
/// # Errors
///
/// The `ValidationError` of invalid JSON or data, or an exception of a validator function.
pub fn model_validate_json_with(
    class: &Arc<ModelClass>,
    text: &str,
    options: ValidateOptions,
) -> Result<Value, Error> {
    let json = parse_json(text, &class.name)?;
    let mut state = State {
        input_type: InputType::Json,
        ..options.state()
    };
    validate_model(class, Input::Json(&json), &mut state)
        .map_err(|e| into_error(e, &class.name, InputType::Json))
}

/// The JSON of a `validate_json` call, or its `json_invalid` error under `title`.
pub(crate) fn parse_json(text: &str, title: &str) -> Result<JsonValue, Error> {
    parse(text).map_err(|error| {
        let kind = ErrorKind::new(
            "json_invalid",
            vec![("error", Value::Str(error.description(text)))],
        );
        Error::Validation(ValidationError {
            title: title.to_owned(),
            input_type: InputType::Json,
            errors: vec![LineError::new(kind, Value::Str(text.to_owned()))],
        })
    })
}

/// The private attributes of a new instance: `None` if the class has none.
///
/// # Errors
///
/// What a factory raises (`init_private_attributes`).
fn new_private(class: &ModelClass) -> Result<Option<Vec<(String, Value)>>, PyErrorValue> {
    if class.private.is_empty() {
        return Ok(None);
    }
    class
        .private
        .iter()
        .map(|(name, factory)| Ok((name.clone(), factory()?)))
        .collect::<Result<Vec<_>, PyErrorValue>>()
        .map(Some)
}

/// Validates an input as the model: the after and wrap model validators around the model
/// itself (`apply_model_validators(..., 'outer')`).
pub(crate) fn validate_model(
    class: &Arc<ModelClass>,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let outer: Vec<&ModelValidatorFn> = class
        .model_validators
        .iter()
        .map(|v| &v.func)
        .filter(|f| !matches!(f, ModelValidatorFn::Before(_)))
        .collect();
    validate_outer(class, &outer, input, state)
}

fn validate_outer(
    class: &Arc<ModelClass>,
    outer: &[&ModelValidatorFn],
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let Some((last, rest)) = outer.split_last() else {
        return model_core(class, input, state);
    };
    let info = crate::validate::Info::default();
    match last {
        ModelValidatorFn::After(func) => {
            let model = validate_outer(class, rest, input, state)?;
            func(&model, &info).map_err(|e| fn_error(e, &input.to_value()))
        }
        ModelValidatorFn::AfterInPlace(func) => {
            let mut model = validate_outer(class, rest, input, state)?;
            func(&mut model, &info).map_err(|e| fn_error(e, &input.to_value()))?;
            Ok(model)
        }
        ModelValidatorFn::Wrap(func) => {
            let value = input.to_value();
            let mut call = |inner: &Value| validate_outer(class, rest, Input::Py(inner), state);
            let mut handler = Handler::new(&mut call);
            func(&value, &mut handler, &info).map_err(|e| fn_error(e, &value))
        }
        ModelValidatorFn::Before(_) => validate_outer(class, rest, input, state),
    }
}

fn fn_error(error: crate::validate::FnError, input: &Value) -> ValError {
    error.into_val_error(input)
}

/// `ModelValidator.validate`: an instance as it is, anything else through the fields.
fn model_core(class: &Arc<ModelClass>, input: Input<'_>, state: &mut State) -> ValResult<Value> {
    // An instance of the generic origin of a parametrized class (`Base` where `Base[Rec]` is
    // expected) is revalidated whatever `revalidate_instances` says.
    let of_origin = |model: &ModelInstance| {
        !model.class.inherits(class)
            && class
                .generic_origin
                .as_ref()
                .is_some_and(|origin| model.class.inherits(origin))
    };
    if let Input::Py(Value::Model(model)) = input
        && (model.class.inherits(class) || of_origin(model))
    {
        let revalidate = of_origin(model)
            || match class.config.revalidate_instances {
                Revalidate::Never => false,
                Revalidate::Always => true,
                Revalidate::SubclassInstances => !Arc::ptr_eq(&model.class, class),
            };
        if !revalidate {
            return Ok(Value::Model(model.clone()));
        }
        // A new instance from `__dict__` and `__pydantic_extra__`, keeping the fields set
        // of the input (a root model sets `root`).
        if class.root {
            let root = model.dict.first().map_or(Value::None, |(_, v)| v.clone());
            return construct(class, Input::Py(&root), None, state);
        }
        let mut dict = Dict::from_str_pairs(model.dict.clone());
        for (key, value) in model.extra.iter().flatten() {
            dict.insert(Value::Str(key.clone()), value.clone());
        }
        return construct(
            class,
            Input::Py(&Value::Dict(dict)),
            Some(model.fields_set.clone()),
            state,
        );
    }
    state.floor_exactness(Exactness::Strict);
    construct(class, input, None, state)
}

/// `ModelValidator.validate_construct`: a new instance from the fields of `input`, with
/// `existing_fields_set` as its fields set where it is given.
fn construct(
    class: &Arc<ModelClass>,
    input: Input<'_>,
    existing_fields_set: Option<Vec<String>>,
    state: &mut State,
) -> ValResult<Value> {
    // `ModelBuilder::root` declares the one field `root`; a class marked root without a
    // field validates as a model without fields.
    if let (true, Some(field)) = (class.root, class.fields.first()) {
        let old_field_name = state.field_name.replace("root".to_owned());
        let output = validate(&field.schema, input, state);
        state.field_name = old_field_name;
        return Ok(Value::Model(Box::new(ModelInstance {
            class: Arc::clone(class),
            dict: vec![("root".to_owned(), output?)],
            fields_set: vec!["root".to_owned()],
            extra: None,
            private: None,
        })));
    }
    let before: Vec<_> = class
        .model_validators
        .iter()
        .filter_map(|v| match &v.func {
            ModelValidatorFn::Before(func) => Some(func),
            _ => None,
        })
        .collect();
    let (dict, extra, fields_set) = validate_inner(class, &before, input, state)?;
    Ok(Value::Model(Box::new(ModelInstance {
        class: Arc::clone(class),
        dict,
        fields_set: existing_fields_set.unwrap_or(fields_set),
        extra,
        private: new_private(class).map_err(ValError::Raised)?,
    })))
}

type Fields = (
    Vec<(String, Value)>,
    Option<Vec<(String, Value)>>,
    Vec<String>,
);

/// The before model validators around the fields (`apply_model_validators(..., 'inner')`):
/// the one defined last runs first.
fn validate_inner(
    class: &Arc<ModelClass>,
    before: &[&crate::validate::ValidatorFn],
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Fields> {
    let Some((last, rest)) = before.split_last() else {
        return model_fields(class, input, state);
    };
    let value = input.to_value();
    let output =
        last(&value, &crate::validate::Info::default()).map_err(|e| fn_error(e, &value))?;
    validate_inner(class, rest, Input::Py(&output), state)
}

/// The key of an input mapping, Python or JSON.
enum Mapping<'a> {
    Py(&'a Dict),
    Json(&'a [(String, JsonValue)]),
}

/// The priority of a key among the lookup keys of a field (`LookupFieldPriority`): an alias
/// with its index, or the field name, which ranks below every alias when the field has
/// any (`LookupType::Name`) and stands alone otherwise (`LookupType::Both`).
#[derive(Debug, Clone, Copy)]
enum LookupPriority {
    Alias(usize),
    Name,
    Both,
}

impl LookupPriority {
    fn of(field: &ModelField, position: usize) -> Self {
        if !field.lookup_has_alias {
            Self::Both
        } else if field.lookup.get(position) == Some(&field.name)
            && position + 1 == field.lookup.len()
        {
            // populate_by_name: the name after the aliases.
            Self::Name
        } else {
            Self::Alias(position)
        }
    }

    /// `is_higher_priority_than`.
    fn is_higher_than(self, other: Self) -> bool {
        match (self, other) {
            (Self::Name, _) => false,
            (_, Self::Name) => true,
            (Self::Alias(a), Self::Alias(b)) => a < b,
            (Self::Both, Self::Alias(b)) => 0 < b,
            (Self::Alias(_) | Self::Both, Self::Both) => false,
        }
    }

    /// `is_maximum_priority_for_lookup_type` with validation by alias (and by name with
    /// `populate_by_name`).
    fn is_maximum(self) -> bool {
        match self {
            Self::Both => true,
            Self::Alias(index) => index == 0,
            Self::Name => false,
        }
    }
}

/// `ModelFieldsValidator.validate`.
#[allow(clippy::too_many_lines, reason = "one function in pydantic-core")]
fn model_fields(class: &Arc<ModelClass>, input: Input<'_>, state: &mut State) -> ValResult<Fields> {
    let mapping = match input {
        Input::Py(Value::Dict(dict)) => Mapping::Py(dict),
        Input::Json(JsonValue::Object(pairs)) => Mapping::Json(pairs),
        _ => {
            return Err(ValError::new(
                ErrorKind::new(
                    "model_type",
                    vec![("class_name", Value::Str(class.name.clone()))],
                ),
                input.to_value(),
            ));
        }
    };
    let extra_behavior = state.extra.unwrap_or(class.config.extra);
    let mut output: Vec<(String, Value)> = Vec::new();
    let mut errors: Vec<LineError> = Vec::new();
    let mut fields_set: Vec<String> = Vec::new();
    let mut fields_set_count = 0;
    let mut used_keys: Vec<String> = Vec::new();

    // JSON: one pass over the keys (`validate_json_by_iteration`). A key is offered to every
    // field it names; a field keeps it unless its current key has a higher priority
    // (`offer_field_input`). A key stays a possible extra unless a field kept it as its
    // highest-priority key (`is_maximum_priority_for_lookup_type`); after the pass the key
    // each field uses is marked consumed. Possible extras keep the position of their first
    // occurrence and the value of their last.
    let model_has_alias = class.fields.iter().any(|f| f.lookup_has_alias);
    let mut json_found: Vec<Option<(usize, &str, &JsonValue)>> = vec![None; class.fields.len()];
    let mut json_extra: Vec<(&str, &JsonValue, bool)> = Vec::new();
    if let Mapping::Json(pairs) = &mapping {
        for (key, value) in *pairs {
            let mut might_be_extra = true;
            for (index, field) in class.fields.iter().enumerate() {
                let Some(position) = field.lookup.iter().position(|k| k == key) else {
                    continue;
                };
                let priority = LookupPriority::of(field, position);
                let offered = match json_found[index] {
                    Some((current, _, _)) => {
                        !LookupPriority::of(field, current).is_higher_than(priority)
                    }
                    None => true,
                };
                if offered {
                    json_found[index] = Some((position, key.as_str(), value));
                    if !model_has_alias || priority.is_maximum() {
                        might_be_extra = false;
                    }
                }
            }
            if might_be_extra {
                match json_extra.iter_mut().find(|(k, _, _)| *k == key) {
                    Some(entry) => {
                        entry.1 = value;
                        entry.2 = false;
                    }
                    None => json_extra.push((key.as_str(), value, false)),
                }
            }
        }
        for (_, key, _) in json_found.iter().flatten() {
            if let Some(entry) = json_extra.iter_mut().find(|(k, _, _)| k == key) {
                entry.2 = true;
            }
        }
    }

    let old_data = state.data.take();
    let old_field_name = state.field_name.take();
    for (index, field) in class.fields.iter().enumerate() {
        state.data = Some(output.clone());
        state.field_name = Some(field.name.clone());
        let found: Option<(String, Input<'_>)> = match &mapping {
            Mapping::Py(dict) => field.lookup.iter().find_map(|key| {
                dict.get_str(key)
                    .map(|value| (key.clone(), Input::Py(value)))
            }),
            Mapping::Json(_) => {
                json_found[index].map(|(_, key, value)| (key.to_owned(), Input::Json(value)))
            }
        };
        if let Some((key, value)) = found {
            used_keys.push(key.clone());
            match validate(&field.schema, value, state) {
                Ok(value) => {
                    output.push((field.name.clone(), value));
                    fields_set.push(field.name.clone());
                    fields_set_count += 1;
                }
                Err(ValError::Lines(lines)) => {
                    // `loc_by_alias`: the key the value was found under.
                    errors.extend(
                        lines
                            .into_iter()
                            .map(|line| line.with_outer(LocItem::Str(key.clone()))),
                    );
                }
                Err(raised) => {
                    state.data = old_data;
                    state.field_name = old_field_name;
                    return Err(raised);
                }
            }
            continue;
        }
        let default = match &field.field.default {
            Default::Required => None,
            Default::Value(value) => Some(value.clone()),
            Default::Factory(factory, _) => Some(factory().map_err(ValError::Raised)?),
        };
        match default {
            None => {
                let loc = match field.lookup.first() {
                    Some(alias) if field.lookup_has_alias => alias.clone(),
                    _ => field.name.clone(),
                };
                errors.push(
                    LineError::new(ErrorKind::simple("missing"), input.to_value())
                        .with_outer(LocItem::Str(loc)),
                );
            }
            Some(value) if field.validate_default => {
                match validate(&field.schema, Input::Py(&value), state) {
                    Ok(value) => output.push((field.name.clone(), value)),
                    Err(ValError::Lines(lines)) => {
                        errors.extend(
                            lines
                                .into_iter()
                                .map(|line| line.with_outer(LocItem::Str(field.name.clone()))),
                        );
                    }
                    Err(raised) => {
                        state.data = old_data;
                        state.field_name = old_field_name;
                        return Err(raised);
                    }
                }
            }
            Some(value) => output.push((field.name.clone(), value)),
        }
    }
    state.data = old_data;
    state.field_name = old_field_name;
    *state.fields_set_count.get_or_insert(0) += fields_set_count;

    let mut extra: Option<Vec<(String, Value)>> = (extra_behavior == Extra::Allow).then(Vec::new);
    if extra_behavior != Extra::Ignore {
        let mut handle =
            |key: &str, value: Value, errors: &mut Vec<LineError>, fields_set: &mut Vec<String>| {
                match extra_behavior {
                    Extra::Forbid => errors.push(
                        LineError::new(ErrorKind::simple("extra_forbidden"), value)
                            .with_outer(LocItem::Str(key.to_owned())),
                    ),
                    Extra::Allow => {
                        if let Some(extra) = extra.as_mut() {
                            match extra.iter_mut().find(|(k, _)| k == key) {
                                Some(entry) => entry.1 = value,
                                None => extra.push((key.to_owned(), value)),
                            }
                        }
                        fields_set.push(key.to_owned());
                    }
                    Extra::Ignore => {}
                }
            };
        match &mapping {
            Mapping::Py(dict) => {
                for (key, value) in dict.iter() {
                    let Some(text) = key.as_str_like() else {
                        errors.push(
                            LineError::new(ErrorKind::simple("invalid_key"), key.clone())
                                .with_outer(LocItem::from_value(key)),
                        );
                        continue;
                    };
                    if used_keys.iter().any(|k| k == text) {
                        continue;
                    }
                    handle(text, value.clone(), &mut errors, &mut fields_set);
                }
            }
            Mapping::Json(_) => {
                for (key, value, _) in json_extra.iter().filter(|(_, _, consumed)| !consumed) {
                    handle(key, json_to_value(value), &mut errors, &mut fields_set);
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(ValError::Lines(errors));
    }
    Ok((output, extra, fields_set))
}

// --------------------------------------------------------------------------------------
// Assignment
// --------------------------------------------------------------------------------------

/// `type(instance).__pydantic_validator__.validate_assignment(instance, name, value)`: the
/// validation of an assignment without `BaseModel.__setattr__`, so also on a class without
/// `validate_assignment` and on a frozen class (a frozen field still fails; pydantic does not
/// put the frozen config into the core schema).
///
/// Returns what the core entry returns: the instance after the assignment, or what a model
/// validator returned instead (an after validator that returns another instance, a wrap
/// validator that returns something else); `instance` holds the state after the
/// assignment either way.
///
/// # Errors
///
/// The `ValidationError` of an invalid value, a frozen field or an unknown attribute;
/// `TypeError` for a value that is not a model.
pub fn validate_assignment(instance: &mut Value, name: &str, value: Value) -> Result<Value, Error> {
    let Value::Model(model) = instance else {
        return Err(Error::Raised(PyErrorValue {
            class: "TypeError".into(),
            message: "validate_assignment of a value that is not a model".into(),
        }));
    };
    let class = Arc::clone(&model.class);
    let mut state = State::default();
    let assigned = assign_outer(
        &class,
        &outer_validators(&class),
        instance,
        name,
        &value,
        &mut state,
    )
    .map_err(|e| into_error(e, &class.name, InputType::Python))?;
    Ok(assigned.into_value(instance))
}

/// `setattr(instance, name, value)`: `BaseModel.__setattr__` of pydantic 2.14.4.
///
/// # Errors
///
/// The `ValidationError` of a frozen model or field or of an invalid value (with
/// `validate_assignment`), `AttributeError` for a computed field (a property without a
/// setter), or `ValueError` for an unknown field.
pub fn setattr(instance: &mut Value, name: &str, value: Value) -> Result<(), Error> {
    let Value::Model(model) = instance else {
        return Err(Error::Raised(PyErrorValue {
            class: "TypeError".into(),
            message: "setattr of a value that is not a model".into(),
        }));
    };
    let class = Arc::clone(&model.class);
    let frozen_error = |type_name: &str| {
        Error::Validation(ValidationError {
            title: class.name.clone(),
            input_type: InputType::Python,
            errors: vec![
                LineError::new(ErrorKind::simple(type_name), value.clone())
                    .with_outer(LocItem::Str(name.to_owned())),
            ],
        })
    };
    // `_setattr_handler`: a name with a leading underscore is a private attribute if the
    // class declares it, else a plain attribute of the object (`object.__setattr__`, in
    // `__dict__` but no field), before the frozen and validation checks.
    if name.starts_with('_') {
        if class.private.iter().any(|(n, _)| n == name) {
            let private = model.private.get_or_insert_with(Vec::new);
            match private.iter_mut().find(|(k, _)| k == name) {
                Some(entry) => entry.1 = value,
                None => private.push((name.to_owned(), value)),
            }
        } else {
            model.set_dict(name, value);
        }
        return Ok(());
    }
    if class.config.frozen {
        return Err(frozen_error("frozen_instance"));
    }
    if class.field(name).is_some_and(|f| f.field.frozen) {
        return Err(frozen_error("frozen_field"));
    }
    // A computed field is a property without a setter: `property.__set__` raises after the
    // frozen check and before any validator.
    if class.computed.iter().any(|computed| computed.name == name) {
        return Err(Error::Raised(PyErrorValue {
            class: "AttributeError".into(),
            message: format!("property '{name}' of '{}' object has no setter", class.name),
        }));
    }
    if class.config.validate_assignment {
        // `BaseModel.__setattr__` discards what the core entry returns.
        let mut state = State::default();
        return assign_outer(
            &class,
            &outer_validators(&class),
            instance,
            name,
            &value,
            &mut state,
        )
        .map(|_| ())
        .map_err(|e| into_error(e, &class.name, InputType::Python));
    }
    if class.field(name).is_none() {
        if class.config.extra != Extra::Allow {
            return Err(Error::Raised(PyErrorValue {
                class: "ValueError".into(),
                message: format!("\"{}\" object has no field \"{name}\"", class.name),
            }));
        }
        let extra = model.extra.get_or_insert_with(Vec::new);
        match extra.iter_mut().find(|(k, _)| k == name) {
            Some(entry) => entry.1 = value,
            None => extra.push((name.to_owned(), value)),
        }
        model.add_field_set(name);
        return Ok(());
    }
    model.set_dict(name, value);
    model.add_field_set(name);
    Ok(())
}

fn outer_validators(class: &ModelClass) -> Vec<ModelValidatorFn> {
    class
        .model_validators
        .iter()
        .map(|v| v.func.clone())
        .filter(|f| !matches!(f, ModelValidatorFn::Before(_)))
        .collect()
}

/// What a validator of an assignment returns: the instance assigned to, or another value
/// (what pydantic-core's `validate_assignment` returns through the enclosing validators).
enum Assigned {
    /// The target of the assignment, in its current state.
    Target,
    /// Another value: what an after validator or a wrap validator returned.
    Other(Value),
}

impl Assigned {
    /// The value, the target's current state for [`Assigned::Target`].
    fn into_value(self, target: &Value) -> Value {
        match self {
            Self::Target => target.clone(),
            Self::Other(value) => value,
        }
    }

    /// What a function returned: the target where it returned the value it was given in
    /// the target's state (`return self`), else another value.
    fn returned(output: Value, target: &Value, was_target: bool) -> Self {
        if was_target && same_object(&output, target) {
            Self::Target
        } else {
            Self::Other(output)
        }
    }
}

/// Whether `output` is `target` as a function returns `self`: a model of the same class
/// with the same `__dict__`, fields set, extra and private attributes (this crate's values
/// are not shared objects, so the state stands in for the identity).
fn same_object(output: &Value, target: &Value) -> bool {
    let (Value::Model(x), Value::Model(y)) = (output, target) else {
        return false;
    };
    let pairs_eq = |p: &[(String, Value)], q: &[(String, Value)]| {
        p.len() == q.len()
            && p.iter()
                .zip(q)
                .all(|((a, u), (b, v))| a == b && crate::value::py_eq(u, v))
    };
    Arc::ptr_eq(&x.class, &y.class)
        && x.fields_set == y.fields_set
        && pairs_eq(&x.dict, &y.dict)
        && match (&x.extra, &y.extra) {
            (Some(p), Some(q)) => pairs_eq(p, q),
            (None, None) => true,
            _ => false,
        }
        && match (&x.private, &y.private) {
            (Some(p), Some(q)) => pairs_eq(p, q),
            (None, None) => true,
            _ => false,
        }
}

/// The validators of an assignment from the outside in (`outer`, after and wrap model
/// validators, the last one outermost), then the model's own `validate_assignment`.
/// `instance` is the target the assignment writes to; a validator's result passes to the
/// validator around it. The input of a function's error is the target in its state then.
fn assign_outer(
    class: &Arc<ModelClass>,
    outer: &[ModelValidatorFn],
    instance: &mut Value,
    name: &str,
    value: &Value,
    state: &mut State,
) -> ValResult<Assigned> {
    let Some((last, rest)) = outer.split_last() else {
        assign_core(class, instance, name, value, state)?;
        return Ok(Assigned::Target);
    };
    let info = crate::validate::Info::default();
    match last {
        // `FunctionAfterValidator.validate_assignment`: the function gets what the inner
        // validator returned.
        ModelValidatorFn::After(func) => {
            let inner = assign_outer(class, rest, instance, name, value, state)?;
            let was_target = matches!(inner, Assigned::Target);
            let input = inner.into_value(instance);
            let output = func(&input, &info).map_err(|e| fn_error(e, instance))?;
            Ok(Assigned::returned(output, instance, was_target))
        }
        // The function changes what it gets: the target, or another value it returns.
        ModelValidatorFn::AfterInPlace(func) => {
            match assign_outer(class, rest, instance, name, value, state)? {
                Assigned::Target => {
                    func(instance, &info).map_err(|e| fn_error(e, instance))?;
                    Ok(Assigned::Target)
                }
                Assigned::Other(mut other) => {
                    func(&mut other, &info).map_err(|e| fn_error(e, instance))?;
                    Ok(Assigned::Other(other))
                }
            }
        }
        // `FunctionWrapValidator.validate_assignment`: the function gets the target, and the
        // handler assigns to the value it is given. Given the target (the same reference),
        // it changes the target; given another value (a copy), that value.
        ModelValidatorFn::Wrap(func) => {
            let model = instance.clone();
            let mut current = instance.clone();
            let mut changed = false;
            let result = {
                let mut call = |inner: &Value| {
                    if std::ptr::eq(inner, &model) {
                        changed = true;
                        let assigned = assign_outer(class, rest, &mut current, name, value, state)?;
                        Ok(assigned.into_value(&current))
                    } else {
                        let mut other = inner.clone();
                        let assigned = assign_outer(class, rest, &mut other, name, value, state)?;
                        Ok(assigned.into_value(&other))
                    }
                };
                let mut handler = Handler::new(&mut call);
                func(&model, &mut handler, &info)
            };
            if changed {
                *instance = current;
            }
            let output = result.map_err(|e| fn_error(e, instance))?;
            Ok(Assigned::returned(output, instance, true))
        }
        ModelValidatorFn::Before(_) => assign_outer(class, rest, instance, name, value, state),
    }
}

/// `ModelValidator.validate_assignment` and `ModelFieldsValidator.validate_assignment`.
fn assign_core(
    class: &Arc<ModelClass>,
    instance: &mut Value,
    name: &str,
    value: &Value,
    state: &mut State,
) -> ValResult<()> {
    let Value::Model(model) = instance else {
        return Ok(());
    };
    if let (true, Some(field)) = (class.root, class.fields.first()) {
        if name != "root" {
            return Err(no_such_attribute(name, value));
        }
        state.field_name = Some("root".into());
        let output = validate(&field.schema, Input::Py(value), state)?;
        model.set_dict("root", output);
        return Ok(());
    }
    let mut input_dict = Dict::from_str_pairs(model.dict.clone());
    for (key, extra_value) in model.extra.iter().flatten() {
        input_dict.insert(Value::Str(key.clone()), extra_value.clone());
    }
    input_dict.insert(Value::Str(name.to_owned()), value.clone());
    let mut input_value = Value::Dict(input_dict);
    for validator in class.model_validators.iter().rev() {
        if let ModelValidatorFn::Before(func) = &validator.func {
            input_value = func(&input_value, &crate::validate::Info::default())
                .map_err(|e| fn_error(e, &input_value))?;
        }
    }
    let Value::Dict(dict) = input_value else {
        return Err(ValError::Raised(PyErrorValue {
            class: "TypeError".into(),
            message: "a before model validator returned no dict on assignment".into(),
        }));
    };
    let mut pairs: Vec<(String, Value)> = dict
        .into_pairs()
        .into_iter()
        .map(|(k, v)| (k.as_str_like().map_or_else(|| k.repr(), str::to_owned), v))
        .collect();
    let set = |pairs: &mut Vec<(String, Value)>, output: Value| match pairs
        .iter_mut()
        .find(|(k, _)| k == name)
    {
        Some(entry) => entry.1 = output,
        None => pairs.push((name.to_owned(), output)),
    };
    if let Some(field) = class.field(name) {
        if field.field.frozen {
            return Err(ValError::Lines(vec![
                LineError::new(ErrorKind::simple("frozen_field"), value.clone())
                    .with_outer(LocItem::Str(name.to_owned())),
            ]));
        }
        state.data = Some(pairs.iter().filter(|(k, _)| k != name).cloned().collect());
        state.field_name = Some(name.to_owned());
        let output = validate(&field.schema, Input::Py(value), state)
            .map_err(|e| e.with_outer(&LocItem::Str(name.to_owned())))?;
        set(&mut pairs, output);
    } else if class.config.extra == Extra::Allow {
        set(&mut pairs, value.clone());
    } else {
        return Err(no_such_attribute(name, value));
    }
    let extra = if class.config.extra == Extra::Allow {
        let mut fields = Vec::new();
        for field in &class.fields {
            if let Some(position) = pairs.iter().position(|(k, _)| *k == field.name) {
                fields.push(pairs.remove(position));
            }
        }
        let extra = std::mem::replace(&mut pairs, fields);
        Some(extra)
    } else {
        None
    };
    model.dict = pairs;
    model.extra = extra;
    model.add_field_set(name);
    Ok(())
}

fn no_such_attribute(name: &str, value: &Value) -> ValError {
    ValError::Lines(vec![
        LineError::new(
            ErrorKind::new(
                "no_such_attribute",
                vec![("attribute", Value::Str(name.to_owned()))],
            ),
            value.clone(),
        )
        .with_outer(LocItem::Str(name.to_owned())),
    ])
}

// --------------------------------------------------------------------------------------
// Construct, copy, repr
// --------------------------------------------------------------------------------------

/// `Model.model_construct(**values)`.
///
/// # Errors
///
/// What a default factory or a private attribute's factory raises, and the `TypeError` of a
/// root model's call without `root` or with another keyword.
pub fn model_construct(
    class: &Arc<ModelClass>,
    values: Vec<(String, Value)>,
) -> Result<Value, PyErrorValue> {
    // `RootModel.model_construct(cls, root, _fields_set=None)`: `root` is a required
    // argument, also where the root has a default, and the only keyword it takes.
    if class.root {
        if let Some((name, _)) = values.iter().find(|(name, _)| name != "root") {
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: format!(
                    "RootModel.model_construct() got an unexpected keyword argument '{name}'"
                ),
            });
        }
        if values.is_empty() {
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: "RootModel.model_construct() missing 1 required positional argument: \
                          'root'"
                    .into(),
            });
        }
    }
    let mut values = values;
    let mut take = |key: &str| {
        values
            .iter()
            .position(|(k, _)| k == key)
            .map(|p| values.remove(p).1)
    };
    let mut dict: Vec<(String, Value)> = Vec::new();
    let mut fields_set: Vec<String> = Vec::new();
    for field in &class.fields {
        let mut found = None;
        if let Some(alias) = &field.field.alias {
            found = take(alias);
        }
        if found.is_none() {
            let aliases: Vec<String> = if field.field.validation_alias.is_empty() {
                field.field.alias.iter().cloned().collect()
            } else {
                field.field.validation_alias.clone()
            };
            for alias in aliases {
                if let Some(value) = take(&alias) {
                    found = Some(value);
                    break;
                }
            }
        }
        if found.is_none() {
            found = take(&field.name);
        }
        match found {
            Some(value) => {
                dict.push((field.name.clone(), value));
                fields_set.push(field.name.clone());
            }
            None => match &field.field.default {
                Default::Required => {}
                Default::Value(value) => dict.push((field.name.clone(), value.clone())),
                Default::Factory(factory, _) => dict.push((field.name.clone(), factory()?)),
            },
        }
    }
    let extra = (class.config.extra == Extra::Allow && !class.root).then_some(values);
    Ok(Value::Model(Box::new(ModelInstance {
        class: Arc::clone(class),
        dict,
        fields_set,
        extra,
        private: new_private(class)?,
    })))
}

/// `instance.model_copy(update=update, deep=deep)`: values are copied as they are (this
/// crate's values hold no shared objects, so the copy is always deep).
#[must_use]
pub fn model_copy(instance: &Value, update: Option<Vec<(String, Value)>>, deep: bool) -> Value {
    let _ = deep;
    let mut copied = instance.clone();
    let Value::Model(model) = &mut copied else {
        return copied;
    };
    if let Some(update) = update
        && !update.is_empty()
    {
        let allow = model.class.config.extra == Extra::Allow;
        let class = Arc::clone(&model.class);
        for (key, value) in &update {
            if allow && class.field(key).is_none() {
                let extra = model.extra.get_or_insert_with(Vec::new);
                match extra.iter_mut().find(|(k, _)| k == key) {
                    Some(entry) => entry.1 = value.clone(),
                    None => extra.push((key.clone(), value.clone())),
                }
            } else {
                model.set_dict(key, value.clone());
            }
        }
        for (key, _) in &update {
            model.add_field_set(key);
        }
    }
    copied
}

/// `__repr_args__` joined as `__repr_str__` does. `__repr_args__` fetches the computed fields
/// with `repr` first, then yields the fields of `__dict__` with `repr`, the extra and the
/// computed values; `__repr_str__` writes the reprs in that order. So an exception of a
/// computed field comes before one of a value's repr.
fn repr_str(model: &ModelInstance, separator: &str) -> Result<String, PyErrorValue> {
    let computed: Vec<(&str, Value)> = model
        .class
        .computed
        .iter()
        .filter(|c| c.repr)
        .map(|c| Ok((c.name.as_str(), (c.func)(model)?)))
        .collect::<Result<_, PyErrorValue>>()?;
    let mut args: Vec<String> = Vec::new();
    for (key, value) in model
        .dict
        .iter()
        .filter(|(key, _)| model.class.field(key).is_some_and(|f| f.field.repr))
        .chain(model.extra.iter().flatten())
    {
        args.push(format!("{key}={}", value.try_repr()?));
    }
    for (name, value) in &computed {
        args.push(format!("{name}={}", value.try_repr()?));
    }
    Ok(args.join(separator))
}

/// `repr(instance)`, or `<unprintable {class} object>` where it raises (see [`Value::repr`]).
#[must_use]
pub fn model_repr(model: &ModelInstance) -> String {
    try_model_repr(model).unwrap_or_else(|_| format!("<unprintable {} object>", model.class.name))
}

/// `repr(instance)`.
///
/// # Errors
///
/// What a computed field raises (`AttributeError` of a field that `model_construct` left
/// out).
pub fn try_model_repr(model: &ModelInstance) -> Result<String, PyErrorValue> {
    Ok(format!("{}({})", model.class.name, repr_str(model, ", ")?))
}

/// `str(instance)`, or `<unprintable {class} object>` where it raises.
#[must_use]
pub fn model_str(model: &ModelInstance) -> String {
    try_model_str(model).unwrap_or_else(|_| format!("<unprintable {} object>", model.class.name))
}

/// `str(instance)`.
///
/// # Errors
///
/// What a computed field raises.
pub fn try_model_str(model: &ModelInstance) -> Result<String, PyErrorValue> {
    repr_str(model, " ")
}
