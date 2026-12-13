//! Models: `model_validate`, `model_validate_json`, assignment, `model_construct`,
//! `model_copy`, `repr` and `str` (pydantic 2.14.4 `main.py`; pydantic-core 2.50.5
//! `validators/model.rs` and `validators/model_fields.rs`).

use crate::stack::Releasing;
use std::borrow::Cow;
use std::sync::Arc;

use crate::errors::{
    ErrorKind, InputType, LineError, LocItem, ValError, ValResult, ValidationError,
};
use crate::json::{JsonValue, parse};
use crate::schema::{
    AliasChoice, AliasPath, Default, Extra, ModelClass, ModelField, ModelValidatorFn, PathItem,
    Revalidate,
};
use crate::validate::{Exactness, FnError, Handler, Input, State, json_to_value, validate};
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
    /// `by_alias`: overrides `validate_by_alias` of every model the call validates.
    pub by_alias: Option<bool>,
    /// `by_name`: overrides `validate_by_name` of every model the call validates.
    pub by_name: Option<bool>,
}

impl ValidateOptions {
    pub(crate) fn state(self) -> State {
        State {
            strict: self.strict,
            extra: self.extra,
            by_alias: self.by_alias,
            by_name: self.by_name,
            ..State::default()
        }
    }

    /// The check of `BaseModel.model_validate`: `by_alias=False` needs `by_name=True`.
    pub(crate) fn check(self) -> Result<(), Error> {
        if self.by_alias == Some(false) && self.by_name != Some(true) {
            return Err(Error::Raised(PyErrorValue {
                class: "PydanticUserError".into(),
                message: "At least one of `by_alias` or `by_name` must be set to True.\n\n\
                          For further information visit \
                          https://errors.pydantic.dev/2.14/u/validate-by-alias-and-name-false"
                    .into(),
            }));
        }
        Ok(())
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

/// `Model.model_validate(data, strict=..., extra=..., by_alias=..., by_name=...)`.
///
/// # Errors
///
/// The `ValidationError` of invalid data, or an exception of a validator function.
pub fn model_validate_with(
    class: &Arc<ModelClass>,
    data: &Value,
    options: ValidateOptions,
) -> Result<Value, Error> {
    options.check()?;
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

/// `Model.model_validate_json(text, strict=..., extra=..., by_alias=..., by_name=...)`.
///
/// # Errors
///
/// The `ValidationError` of invalid JSON or data, or an exception of a validator function.
pub fn model_validate_json_with(
    class: &Arc<ModelClass>,
    text: &str,
    options: ValidateOptions,
) -> Result<Value, Error> {
    options.check()?;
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

/// The private attributes of an instance validated from `input` (`model_post_init` called by
/// the model validator): a factory's `ValueError` or `AssertionError` becomes the
/// `value_error` or `assertion_error` of the input, as pydantic-core converts what
/// `model_post_init` raises; other exceptions propagate.
fn validated_private(
    class: &ModelClass,
    input: &Input<'_>,
) -> ValResult<Option<Vec<(String, Value)>>> {
    new_private(class).map_err(|error| match error.class.as_str() {
        "ValueError" => FnError::Value(error.message).into_val_error(&input.to_value()),
        "AssertionError" => FnError::Assertion(error.message).into_val_error(&input.to_value()),
        _ => ValError::Raised(error),
    })
}

/// The before model validators of the class (`apply_model_validators(..., 'inner')`), in the
/// order of the declaration.
fn before_validators(class: &ModelClass) -> Vec<&crate::validate::ValidatorFn> {
    class
        .model_validators
        .iter()
        .filter_map(|v| match &v.func {
            ModelValidatorFn::Before(func) => Some(func),
            _ => None,
        })
        .collect()
}

/// The root of a root model: the before model validators around the root's schema, the
/// one defined last running first.
fn validate_root(
    field: &ModelField,
    before: &[&crate::validate::ValidatorFn],
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let Some((last, rest)) = before.split_last() else {
        let old_field_name = state.field_name.replace("root".to_owned());
        let output = validate(&field.schema, input, state);
        state.field_name = old_field_name;
        return output;
    };
    // The copy of the input and what the function returns are released without recursion.
    let value = Releasing::new(input.to_value());
    let output = Releasing::new(
        last(value.get(), &crate::validate::Info::default())
            .map_err(|e| fn_error(e, value.get()))?,
    );
    validate_root(field, rest, Input::Py(output.get()), state)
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
    let before = before_validators(class);
    if let (true, Some(field)) = (class.root, class.fields.first()) {
        // The fields validated are released without recursion where a private factory
        // fails.
        let root = Releasing::new(validate_root(field, &before, input, state)?);
        let private = validated_private(class, &input)?;
        return Ok(Value::Model(Box::new(ModelInstance {
            class: Arc::clone(class),
            dict: vec![("root".to_owned(), root.take())],
            fields_set: vec!["root".to_owned()],
            extra: None,
            private,
        })));
    }
    let (dict, extra, fields_set) = validate_inner(class, &before, input, state)?;
    let (dict, extra) = (Releasing::new(dict), Releasing::new(extra));
    let private = validated_private(class, &input)?;
    Ok(Value::Model(Box::new(ModelInstance {
        class: Arc::clone(class),
        dict: dict.take(),
        fields_set: existing_fields_set.unwrap_or(fields_set),
        extra: extra.take(),
        private,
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
    let value = Releasing::new(input.to_value());
    let output = Releasing::new(
        last(value.get(), &crate::validate::Info::default())
            .map_err(|e| fn_error(e, value.get()))?,
    );
    validate_inner(class, rest, Input::Py(output.get()), state)
}

/// The key of an input mapping, Python or JSON.
enum Mapping<'a> {
    Py(&'a Dict),
    Json(&'a [(String, JsonValue)]),
}

/// Whether a lookup path is a field's name or one of its aliases, and what a call looks up
/// (`LookupType`): a field without aliases looks its name up as both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LookupType {
    Name,
    Alias,
    Both,
}

impl LookupType {
    /// `LookupType::from_bools`.
    fn of(by_alias: bool, by_name: bool) -> Option<Self> {
        match (by_alias, by_name) {
            (true, true) => Some(Self::Both),
            (true, false) => Some(Self::Alias),
            (false, true) => Some(Self::Name),
            (false, false) => None,
        }
    }

    /// `matches`: the two share a kind.
    fn matches(self, other: Self) -> bool {
        self == Self::Both || other == Self::Both || self == other
    }
}

/// The priority of a lookup path of a field (`LookupFieldPriority`): an alias with its
/// index, or the name, which ranks below every alias of the field.
#[derive(Debug, Clone, Copy)]
struct Priority {
    kind: LookupType,
    alias_index: usize,
}

impl Priority {
    /// `is_higher_priority_than`.
    fn is_higher_than(self, other: Self) -> bool {
        if self.kind == LookupType::Name {
            false
        } else if other.kind == LookupType::Name {
            true
        } else {
            self.alias_index < other.alias_index
        }
    }

    /// `is_maximum_priority_for_lookup_type`.
    fn is_maximum(self, lookup: LookupType) -> bool {
        match (self.kind, lookup) {
            (LookupType::Both, _) | (LookupType::Name, LookupType::Name) => true,
            (LookupType::Alias, LookupType::Alias | LookupType::Both) => self.alias_index == 0,
            _ => false,
        }
    }
}

/// A lookup path of a field of the class (`LookupFieldInfo` with its path).
struct PathInfo {
    field: usize,
    priority: Priority,
    path: AliasPath,
}

/// `for_each_path`: every field's name, then its aliases, in field order.
fn path_infos(class: &ModelClass) -> Vec<PathInfo> {
    let mut infos = Vec::new();
    for (field_index, field) in class.fields.iter().enumerate() {
        let kind = if field.aliases.is_empty() {
            LookupType::Both
        } else {
            LookupType::Name
        };
        infos.push(PathInfo {
            field: field_index,
            priority: Priority {
                kind,
                alias_index: 0,
            },
            path: AliasPath::key(&field.name),
        });
        for (alias_index, path) in field.aliases.iter().enumerate() {
            infos.push(PathInfo {
                field: field_index,
                priority: Priority {
                    kind: LookupType::Alias,
                    alias_index,
                },
                path: path.clone(),
            });
        }
    }
    infos
}

/// `LookupPathCollection.lookup_paths`: the aliases where the call looks aliases up, then
/// the name where it looks names up or the field has no alias.
fn lookup_paths(field: &ModelField, lookup: LookupType) -> Vec<AliasPath> {
    let mut paths = Vec::new();
    if lookup.matches(LookupType::Alias) {
        paths.extend(field.aliases.iter().cloned());
    }
    if field.aliases.is_empty() || lookup.matches(LookupType::Name) {
        paths.push(AliasPath::key(&field.name));
    }
    paths
}

/// `LookupPath.apply_error_loc` with `loc_by_alias`: the error located at the whole path.
fn at_path(line: LineError, path: &AliasPath) -> LineError {
    let mut line = line;
    for item in path.rest.iter().rev() {
        line = line.with_outer(match item {
            PathItem::Key(key) => LocItem::Str(key.clone()),
            PathItem::Index(index) => LocItem::Int(*index),
        });
    }
    line.with_outer(LocItem::Str(path.first.clone()))
}

/// `PathItem.py_get_item`: an item of a Python value, `None` for a str (never indexed) and
/// where `__getitem__` raises.
fn py_item<'v>(value: &'v Value, item: &PathItem) -> Option<Cow<'v, Value>> {
    match (value, item) {
        (Value::Str(_), _) => None,
        (Value::Dict(dict), PathItem::Key(key)) => dict.get_str(key).map(Cow::Borrowed),
        (Value::Dict(dict), PathItem::Index(index)) => {
            dict.get(&Value::from(*index)).map(Cow::Borrowed)
        }
        (Value::List(items) | Value::Tuple(items), PathItem::Index(index)) => {
            py_index(items.len(), *index).map(|i| Cow::Borrowed(&items[i]))
        }
        // `bytes[i]` is an int.
        (Value::Bytes(bytes), PathItem::Index(index)) => {
            py_index(bytes.len(), *index).map(|i| Cow::Owned(Value::from(i64::from(bytes[i]))))
        }
        _ => None,
    }
}

/// The position of `index` in a sequence of `len` items as Python indexes it.
fn py_index(len: usize, index: i64) -> Option<usize> {
    let len = i64::try_from(len).ok()?;
    let position = if index < 0 { index + len } else { index };
    usize::try_from(position)
        .ok()
        .filter(|&p| i64::try_from(p).is_ok_and(|p| p < len))
}

/// `LookupPath.py_get_dict_item`: the first key in the dict, then each item.
fn py_lookup<'d>(dict: &'d Dict, path: &AliasPath) -> Option<Cow<'d, Value>> {
    walk(dict.get_str(&path.first)?, &path.rest)
}

/// The value at the items `rest` below `first` (`get_impl`).
fn walk<'v>(first: &'v Value, rest: &[PathItem]) -> Option<Cow<'v, Value>> {
    let mut value = Cow::Borrowed(first);
    for item in rest {
        value = match value {
            Cow::Borrowed(inner) => py_item(inner, item)?,
            Cow::Owned(inner) => Cow::Owned(py_item(&inner, item)?.into_owned()),
        };
    }
    Some(value)
}

/// A node of the lookup tree of JSON input with nested paths (`NestedLookupNode`).
#[derive(Default)]
struct Node<'p> {
    /// The paths that end here.
    paths: Vec<usize>,
    map: Vec<(&'p str, Node<'p>)>,
    list: Vec<(i64, Node<'p>)>,
    /// The index of this node among the nodes with children, if it has any.
    branch: Option<usize>,
}

impl<'p> Node<'p> {
    fn child(&mut self, item: &'p PathItem) -> &mut Self {
        let position = match item {
            PathItem::Key(key) => match self.map.iter().position(|(k, _)| k == key) {
                Some(position) => position,
                None => {
                    self.map.push((key, Node::default()));
                    self.map.len() - 1
                }
            },
            PathItem::Index(index) => match self.list.iter().position(|(i, _)| i == index) {
                Some(position) => self.map.len() + position,
                None => {
                    self.list.push((*index, Node::default()));
                    self.map.len() + self.list.len() - 1
                }
            },
        };
        if position < self.map.len() {
            &mut self.map[position].1
        } else {
            let position = position - self.map.len();
            &mut self.list[position].1
        }
    }

    fn number_branches(&mut self, count: &mut usize) {
        if !self.map.is_empty() || !self.list.is_empty() {
            self.branch = Some(*count);
            *count += 1;
        }
        let children = self.map.iter_mut().map(|(_, child)| child);
        for child in children.chain(self.list.iter_mut().map(|(_, child)| child)) {
            child.number_branches(count);
        }
    }

    /// Clears the candidates and the visited marks of this node and the nodes below it.
    fn clear(&self, candidates: &mut [Option<&JsonValue>], visited: &mut [bool]) {
        for &path in &self.paths {
            candidates[path] = None;
        }
        if let Some(branch) = self.branch {
            visited[branch] = false;
        }
        let children = self.map.iter().map(|(_, child)| child);
        for child in children.chain(self.list.iter().map(|(_, child)| child)) {
            child.clear(candidates, visited);
        }
    }

    /// `NestedLookupNode.enter` and the walk below it: a node with children entered again
    /// (a key that repeats) forgets what it found below it before.
    fn enter<'j>(
        &self,
        value: &'j JsonValue,
        candidates: &mut [Option<&'j JsonValue>],
        visited: &mut [bool],
    ) {
        if let Some(branch) = self.branch {
            if visited[branch] {
                self.clear(candidates, visited);
            }
            visited[branch] = true;
        }
        for &path in &self.paths {
            candidates[path] = Some(value);
        }
        match value {
            JsonValue::Object(pairs) if !self.map.is_empty() => {
                for (key, item) in pairs {
                    if let Some((_, child)) = self.map.iter().find(|(k, _)| *k == key) {
                        child.enter(item, candidates, visited);
                    }
                }
            }
            JsonValue::Array(items) if !self.list.is_empty() => {
                for (index, child) in &self.list {
                    if let Some(position) = py_index(items.len(), *index) {
                        child.enter(&items[position], candidates, visited);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Records a possible extra of JSON input: the position of its first occurrence, the value
/// of its last, not consumed (`IndexMap::insert`).
fn possible_extra<'j>(
    extra: &mut Vec<(&'j str, &'j JsonValue, bool)>,
    key: &'j str,
    value: &'j JsonValue,
) {
    match extra.iter_mut().find(|(k, _, _)| *k == key) {
        Some(entry) => {
            entry.1 = value;
            entry.2 = false;
        }
        None => extra.push((key, value, false)),
    }
}

/// The input of a field: a Python value (an item of `bytes` is a new int), or JSON.
enum Found<'a> {
    Py(Cow<'a, Value>),
    Json(&'a JsonValue),
}

/// `offer_field_input`: the path becomes the input of its field unless the call does not
/// look it up or the field holds one of higher priority.
fn offer<'j>(
    inputs: &mut [Option<(Priority, usize, &'j JsonValue)>],
    infos: &[PathInfo],
    info: usize,
    value: &'j JsonValue,
    lookup: LookupType,
) -> bool {
    let PathInfo {
        field, priority, ..
    } = infos[info];
    if !priority.kind.matches(lookup) {
        return false;
    }
    if let Some((existing, _, _)) = inputs[field]
        && existing.is_higher_than(priority)
    {
        return false;
    }
    inputs[field] = Some((priority, info, value));
    true
}

/// `ModelFieldsValidator.validate`.
#[allow(clippy::too_many_lines, reason = "one function in pydantic-core")]
fn model_fields(class: &Arc<ModelClass>, input: Input<'_>, state: &mut State) -> ValResult<Fields> {
    let (config_by_alias, config_by_name) = class.config.validate_by();
    let lookup = LookupType::of(
        state.by_alias.unwrap_or(config_by_alias),
        state.by_name.unwrap_or(config_by_name),
    )
    .ok_or_else(|| {
        ValError::Raised(PyErrorValue {
            class: "ValueError".into(),
            message: "`validate_by_name` and `validate_by_alias` cannot both be set to `False`."
                .into(),
        })
    })?;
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

    // JSON: one pass over the keys (`validate_json_by_iteration`). With flat paths
    // (`LookupTree::Flat`) a key is offered to every path it is; a field keeps it unless it
    // holds one of higher priority (`offer_field_input`), and the key stays a possible
    // extra unless a field kept it as its highest-priority path for the call. With nested
    // paths (`LookupTree::Nested`) every key is a possible extra, and the tree of paths is
    // walked below each key, the last value of a path winning. After the pass the first
    // key of the path each field uses is consumed. Possible extras keep the position of
    // their first occurrence and the value of their last.
    let infos = path_infos(class);
    let mut json_found: Vec<Option<(Priority, usize, &JsonValue)>> = vec![None; class.fields.len()];
    let mut json_extra: Vec<(&str, &JsonValue, bool)> = Vec::new();
    if let Mapping::Json(pairs) = &mapping {
        if infos.iter().any(|info| !info.path.rest.is_empty()) {
            let mut roots: Vec<(&str, Node<'_>)> = Vec::new();
            for (index, info) in infos.iter().enumerate() {
                let root = match roots.iter().position(|(k, _)| *k == info.path.first) {
                    Some(position) => &mut roots[position].1,
                    None => {
                        roots.push((info.path.first.as_str(), Node::default()));
                        &mut roots.last_mut().expect("just pushed").1
                    }
                };
                let mut node = root;
                for item in &info.path.rest {
                    node = node.child(item);
                }
                node.paths.push(index);
            }
            let mut branches = 0;
            for (_, root) in &mut roots {
                root.number_branches(&mut branches);
            }
            let mut candidates: Vec<Option<&JsonValue>> = vec![None; infos.len()];
            let mut visited = vec![false; branches];
            for (key, value) in *pairs {
                possible_extra(&mut json_extra, key, value);
                if let Some((_, root)) = roots.iter().find(|(k, _)| k == key) {
                    root.enter(value, &mut candidates, &mut visited);
                }
            }
            for (info, value) in candidates.into_iter().enumerate() {
                if let Some(value) = value {
                    offer(&mut json_found, &infos, info, value, lookup);
                }
            }
        } else {
            for (key, value) in *pairs {
                let mut might_be_extra = true;
                for (index, info) in infos.iter().enumerate() {
                    if info.path.first == *key
                        && offer(&mut json_found, &infos, index, value, lookup)
                        && info.priority.is_maximum(lookup)
                    {
                        might_be_extra = false;
                    }
                }
                if might_be_extra {
                    possible_extra(&mut json_extra, key, value);
                }
            }
        }
        for (_, info, _) in json_found.iter().flatten() {
            let first = infos[*info].path.first.as_str();
            if let Some(entry) = json_extra.iter_mut().find(|(k, _, _)| *k == first) {
                entry.2 = true;
            }
        }
    }

    let old_data = state.data.take();
    let old_field_name = state.field_name.take();
    for (index, field) in class.fields.iter().enumerate() {
        state.field_name = Some(field.name.clone());
        let found: Option<(AliasPath, Found<'_>)> = match &mapping {
            Mapping::Py(dict) => lookup_paths(field, lookup).into_iter().find_map(|path| {
                let value = py_lookup(dict, &path)?;
                Some((path, Found::Py(value)))
            }),
            Mapping::Json(_) => json_found[index]
                .map(|(_, info, value)| (infos[info].path.clone(), Found::Json(value))),
        };
        if let Some((path, found)) = found {
            used_keys.push(path.first.clone());
            let value = match &found {
                Found::Py(value) => Input::Py(value),
                Found::Json(json) => Input::Json(json),
            };
            match state.with_data(&mut output, |state| validate(&field.schema, value, state)) {
                Ok(value) => {
                    output.push((field.name.clone(), value));
                    fields_set.push(field.name.clone());
                    fields_set_count += 1;
                }
                Err(ValError::Lines(lines)) => {
                    // `loc_by_alias`: the path the value was found at.
                    errors.extend(lines.into_iter().map(|line| at_path(line, &path)));
                }
                Err(raised) => {
                    state.data = old_data;
                    state.field_name = old_field_name;
                    release_fields(output);
                    crate::stack::drop_lines(errors);
                    return Err(raised);
                }
            }
            continue;
        }
        let default = match &field.field.default {
            Default::Required => None,
            Default::Value(value) => Some(value.clone()),
            Default::Factory(factory, _) => match factory() {
                Ok(value) => Some(value),
                Err(raised) => {
                    state.data = old_data;
                    state.field_name = old_field_name;
                    release_fields(output);
                    crate::stack::drop_lines(errors);
                    return Err(ValError::Raised(raised));
                }
            },
        };
        match default {
            None => {
                // `error_loc`: the first alias where the call looks aliases up.
                let path = match field.aliases.first() {
                    Some(first) if lookup.matches(LookupType::Alias) => first.clone(),
                    _ => AliasPath::key(&field.name),
                };
                errors.push(at_path(
                    LineError::new(ErrorKind::simple("missing"), input.to_value()),
                    &path,
                ));
            }
            Some(value) if field.validate_default => {
                let validated = state.with_data(&mut output, |state| {
                    validate(&field.schema, Input::Py(&value), state)
                });
                crate::stack::drop_deep(value);
                match validated {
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
                        release_fields(output);
                        crate::stack::drop_lines(errors);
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
        // The fields validated are discarded: released without recursion.
        release_fields(output);
        release_fields(extra.unwrap_or_default());
        return Err(ValError::Lines(errors));
    }
    Ok((output, extra, fields_set))
}

/// Releases the values of fields without recursion ([`crate::stack::drop_deep`]).
fn release_fields(fields: Vec<(String, Value)>) {
    for (_, value) in fields {
        crate::stack::drop_deep(value);
    }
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
    // The value is validated from a borrow and released here without recursion.
    let value = crate::stack::Releasing::new(value);
    let value = value.get();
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
        value,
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
/// `validate_assignment`), `AttributeError` for a class variable
/// ([`crate::schema::ModelBuilder::class_var`]) or a computed field (a property without a
/// setter), or `ValueError` for an unknown field.
pub fn setattr(instance: &mut Value, name: &str, value: Value) -> Result<(), Error> {
    // Released without recursion on the paths that do not store it, as is a value it
    // replaces.
    let value = crate::stack::Releasing::new(value);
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
                LineError::new(ErrorKind::simple(type_name), value.get().clone())
                    .with_outer(LocItem::Str(name.to_owned())),
            ],
        })
    };
    // `_setattr_handler`: a class variable raises first, also with a leading underscore.
    if class.is_class_var(name) {
        return Err(Error::Raised(PyErrorValue {
            class: "AttributeError".into(),
            message: format!(
                "'{name}' is a ClassVar of `{class_name}` and cannot be set on an instance. \
                 If you want to set a value on the class, use `{class_name}.{name} = value`.",
                class_name = class.name
            ),
        }));
    }
    // A name with a leading underscore is a private attribute if the class declares it,
    // else a plain attribute of the object (`object.__setattr__`, in `__dict__` but no
    // field), before the frozen and validation checks.
    if name.starts_with('_') {
        if class.private.iter().any(|(n, _)| n == name) {
            let private = model.private.get_or_insert_with(Vec::new);
            match private.iter_mut().find(|(k, _)| k == name) {
                Some(entry) => {
                    crate::stack::drop_deep(std::mem::replace(&mut entry.1, value.take()));
                }
                None => private.push((name.to_owned(), value.take())),
            }
        } else if class.computed.iter().any(|computed| computed.name == name) {
            // `object.__setattr__` of a private name: a computed field is a property
            // without a setter.
            return Err(Error::Raised(PyErrorValue {
                class: "AttributeError".into(),
                message: format!("property '{name}' of '{}' object has no setter", class.name),
            }));
        } else {
            model.set_dict(name, value.take());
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
            value.get(),
            &mut state,
        )
        .map(|assigned| {
            if let Assigned::Other(other) = assigned {
                crate::stack::drop_deep(other);
            }
        })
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
            Some(entry) => {
                crate::stack::drop_deep(std::mem::replace(&mut entry.1, value.take()));
            }
            None => extra.push((name.to_owned(), value.take())),
        }
        model.add_field_set(name);
        return Ok(());
    }
    model.set_dict(name, value.take());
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
            crate::stack::drop_deep(output);
            Self::Target
        } else {
            Self::Other(output)
        }
    }
}

/// Whether `output` is `target` as a function returns `self`: a model of the same class
/// with the same `__dict__`, fields set, extra and private attributes (this crate's values
/// are not shared objects, so the state stands in for the identity). The state is compared
/// as the identity of its parts ([`same_state`]), not by Python's `==`: a NaN field is the
/// same object as itself.
fn same_object(output: &Value, target: &Value) -> bool {
    let (Value::Model(x), Value::Model(y)) = (output, target) else {
        return false;
    };
    let pairs_eq = |p: &[(String, Value)], q: &[(String, Value)]| {
        p.len() == q.len()
            && p.iter()
                .zip(q)
                .all(|((a, u), (b, v))| a == b && same_state(u, v))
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

/// Whether two values are the state of one object: the same variant with equal parts,
/// floats of equal bits, the same enum member, the same extension object (`Arc::ptr_eq`),
/// containers with such items in the same order. No `__eq__` runs, so nothing raises.
fn same_state(a: &Value, b: &Value) -> bool {
    let all = |x: &[Value], y: &[Value]| {
        x.len() == y.len() && crate::stack::deep(|| x.iter().zip(y).all(|(p, q)| same_state(p, q)))
    };
    match (a, b) {
        (Value::None, Value::None) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Float(x), Value::Float(y)) => x.to_bits() == y.to_bits(),
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Bytes(x), Value::Bytes(y)) => x == y,
        (Value::List(x), Value::List(y))
        | (Value::Tuple(x), Value::Tuple(y))
        | (Value::Set(x), Value::Set(y))
        | (Value::FrozenSet(x), Value::FrozenSet(y)) => all(x, y),
        (Value::Dict(x), Value::Dict(y)) => {
            x.len() == y.len()
                && crate::stack::deep(|| {
                    x.iter()
                        .zip(y.iter())
                        .all(|((k, v), (l, w))| same_state(k, l) && same_state(v, w))
                })
        }
        (Value::Enum(x), Value::Enum(y)) => x.is(y),
        (Value::Model(_), Value::Model(_)) => crate::stack::deep(|| same_object(a, b)),
        (Value::Exception(x), Value::Exception(y)) => x == y,
        (Value::Ext(x), Value::Ext(y)) => Arc::ptr_eq(&x.0, &y.0),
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
            let input = Releasing::new(inner.into_value(instance));
            let output = func(input.get(), &info).map_err(|e| fn_error(e, instance))?;
            Ok(Assigned::returned(output, instance, was_target))
        }
        // The function changes what it gets: the target, or another value it returns.
        ModelValidatorFn::AfterInPlace(func) => {
            match assign_outer(class, rest, instance, name, value, state)? {
                Assigned::Target => {
                    func(instance, &info).map_err(|e| fn_error(e, instance))?;
                    Ok(Assigned::Target)
                }
                Assigned::Other(other) => {
                    let mut other = Releasing::new(other);
                    func(other.get_mut(), &info).map_err(|e| fn_error(e, instance))?;
                    Ok(Assigned::Other(other.take()))
                }
            }
        }
        // `FunctionWrapValidator.validate_assignment`: the function gets the target, and the
        // handler assigns to the value it is given. Given the target (the same reference),
        // it changes the target; given another value (a copy), that value.
        ModelValidatorFn::Wrap(func) => {
            // The copies are released without recursion.
            let model = Releasing::new(instance.clone());
            let mut current = Releasing::new(instance.clone());
            let mut changed = false;
            let result = {
                let mut call = |inner: &Value| {
                    if std::ptr::eq(inner, model.get()) {
                        changed = true;
                        let assigned =
                            assign_outer(class, rest, current.get_mut(), name, value, state)?;
                        Ok(assigned.into_value(current.get()))
                    } else {
                        let mut other = Releasing::new(inner.clone());
                        let assigned =
                            assign_outer(class, rest, other.get_mut(), name, value, state)?;
                        Ok(assigned.into_value(other.get()))
                    }
                };
                let mut handler = Handler::new(&mut call);
                func(model.get(), &mut handler, &info)
            };
            if changed {
                crate::stack::replace_released(instance, current.take());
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
    // The input, the outputs of the before validators and the entries are copies of the
    // state: released without recursion on every exit.
    let mut input_dict = Dict::from_str_pairs(model.dict.clone());
    for (key, extra_value) in model.extra.iter().flatten() {
        input_dict.insert(Value::Str(key.clone()), extra_value.clone());
    }
    input_dict.insert(Value::Str(name.to_owned()), value.clone());
    let mut input_value = Releasing::new(Value::Dict(input_dict));
    for validator in class.model_validators.iter().rev() {
        if let ModelValidatorFn::Before(func) = &validator.func {
            let output = func(input_value.get(), &crate::validate::Info::default())
                .map_err(|e| fn_error(e, input_value.get()))?;
            input_value.replace(output);
        }
    }
    let dict = match input_value.take() {
        Value::Dict(dict) => dict,
        other => {
            crate::stack::drop_deep(other);
            return Err(ValError::Raised(PyErrorValue {
                class: "TypeError".into(),
                message: "a before model validator returned no dict on assignment".into(),
            }));
        }
    };
    let mut pairs: Releasing<Vec<(String, Value)>> = Releasing::new(
        dict.into_pairs()
            .into_iter()
            .map(|(k, v)| {
                let name = k.as_str_like().map_or_else(|| k.repr(), str::to_owned);
                crate::stack::drop_deep(k);
                (name, v)
            })
            .collect(),
    );
    let set = |pairs: &mut Releasing<Vec<(String, Value)>>, output: Value| match pairs
        .get_mut()
        .iter_mut()
        .find(|(k, _)| k == name)
    {
        Some(entry) => crate::stack::drop_deep(std::mem::replace(&mut entry.1, output)),
        None => pairs.get_mut().push((name.to_owned(), output)),
    };
    if let Some(field) = class.field(name) {
        if field.field.frozen {
            return Err(ValError::Lines(vec![
                LineError::new(ErrorKind::simple("frozen_field"), value.clone())
                    .with_outer(LocItem::Str(name.to_owned())),
            ]));
        }
        // `ValidationInfo.data`: the other entries, lent without a copy.
        let position = pairs.get().iter().position(|(k, _)| k == name);
        let assigned = position.map(|position| pairs.get_mut().remove(position));
        state.field_name = Some(name.to_owned());
        let validated = state.with_data(pairs.get_mut(), |state| {
            validate(&field.schema, Input::Py(value), state)
        });
        if let (Some(position), Some(entry)) = (position, assigned) {
            pairs.get_mut().insert(position, entry);
        }
        let output = validated.map_err(|e| e.with_outer(&LocItem::Str(name.to_owned())))?;
        set(&mut pairs, output);
    } else if class.config.extra == Extra::Allow {
        set(&mut pairs, value.clone());
    } else {
        return Err(no_such_attribute(name, value));
    }
    let mut pairs = pairs.take();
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
    // The state replaced is released without recursion.
    crate::stack::replace_released(&mut model.dict, pairs);
    crate::stack::replace_released(&mut model.extra, extra);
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
    model_construct_with_fields_set(class, values, None)
}

/// `Model.model_construct(_fields_set=fields_set, **values)` (`RootModel.model_construct(
/// root, _fields_set=...)` for a root model): `fields_set` replaces the fields set the
/// values give, where it is given. The factories of the private attributes run, then a
/// private name among the values the fields did not take sets its attribute (and stays in
/// the extra of a model with `extra="allow"`), as `model_construct` updates
/// `__pydantic_private__` after `model_post_init`.
///
/// # Errors
///
/// As [`model_construct`].
pub fn model_construct_with_fields_set(
    class: &Arc<ModelClass>,
    values: Vec<(String, Value)>,
    fields_set: Option<Vec<String>>,
) -> Result<Value, PyErrorValue> {
    // The values not taken and the fields built before an error are released without
    // recursion.
    let mut values = Releasing::new(values);
    // `RootModel.model_construct(cls, root, _fields_set=None)`: `root` is a required
    // argument, also where the root has a default, and the only keyword it takes.
    if class.root {
        if let Some((name, _)) = values.get().iter().find(|(name, _)| name != "root") {
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: format!(
                    "RootModel.model_construct() got an unexpected keyword argument '{name}'"
                ),
            });
        }
        if values.get().is_empty() {
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: "RootModel.model_construct() missing 1 required positional argument: \
                          'root'"
                    .into(),
            });
        }
    }
    let take = |values: &mut Releasing<Vec<(String, Value)>>, key: &str| {
        let values = values.get_mut();
        values
            .iter()
            .position(|(k, _)| k == key)
            .map(|p| values.remove(p).1)
    };
    let mut dict: Releasing<Vec<(String, Value)>> = Releasing::new(Vec::new());
    let mut fields_set_of_values: Vec<String> = Vec::new();
    for field in &class.fields {
        let mut found = None;
        if let Some(alias) = &field.field.alias {
            found = take(&mut values, alias);
        }
        if found.is_none()
            && let Some(validation_alias) = field.field.effective_validation_alias()
        {
            // A str is taken out of the values, an `AliasPath` is searched in them
            // (`search_dict_for_path`) and leaves them as they are.
            for choice in validation_alias.choices() {
                found = match &choice {
                    AliasChoice::Name(name) => take(&mut values, name),
                    AliasChoice::Path(path) => values
                        .get()
                        .iter()
                        .find(|(key, _)| *key == path.first)
                        .and_then(|(_, first)| walk(first, &path.rest))
                        .map(Cow::into_owned),
                };
                if found.is_some() {
                    break;
                }
            }
        }
        if found.is_none() {
            found = take(&mut values, &field.name);
        }
        match found {
            Some(value) => {
                dict.get_mut().push((field.name.clone(), value));
                fields_set_of_values.push(field.name.clone());
            }
            None => match &field.field.default {
                Default::Required => {}
                Default::Value(value) => dict.get_mut().push((field.name.clone(), value.clone())),
                Default::Factory(factory, _) => {
                    let value = factory()?;
                    dict.get_mut().push((field.name.clone(), value));
                }
            },
        }
    }
    let mut private = new_private(class)?;
    if let Some(private) = private.as_mut() {
        for (key, value) in values.get() {
            if let Some(slot) = private.iter_mut().find(|(name, _)| name == key) {
                crate::stack::replace_released(&mut slot.1, value.clone());
            }
        }
    }
    let given = fields_set;
    let fields_set = given.unwrap_or(fields_set_of_values);
    let extra = (class.config.extra == Extra::Allow && !class.root).then(|| values.take());
    let dict = dict.take();
    Ok(Value::Model(Box::new(ModelInstance {
        class: Arc::clone(class),
        dict,
        fields_set,
        extra,
        private,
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
    // `RootModel.__repr_args__` yields `root` alone, whatever its `repr` and the computed
    // fields.
    if model.class.root {
        return match model.dict.first() {
            Some((key, value)) => Ok(format!("{key}={}", value.object_repr()?)),
            None => Ok(String::new()),
        };
    }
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
        args.push(format!("{key}={}", value.object_repr()?));
    }
    for (name, value) in &computed {
        args.push(format!("{name}={}", value.object_repr()?));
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
