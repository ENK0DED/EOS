//! The validators of pydantic-core 2.50.5 (`src/validators/`, `src/input/`): a core schema
//! ([`CoreSchema`]) and the function that validates an input against it.
//!
//! An input is a Python value ([`Value`]) or a JSON value ([`JsonValue`]); the two follow
//! different tables (`input_python.rs`, `input_json.rs`). Every validator returns a Python
//! value or line errors.

use std::fmt;
use std::sync::Arc;

use regex::Regex;

use crate::errors::{ErrorKind, LineError, LocItem, ValError, ValResult, ValidationError};
use crate::json::{JsonValue, number_int};
use crate::schema::{ModelClass, ModelValidatorFn};
use crate::value::{
    Dict, EnumClass, EnumKind, EnumMember, Int, PyErrorValue, Value, int_of_whole_float, py_eq,
};

// --------------------------------------------------------------------------------------
// Input and state
// --------------------------------------------------------------------------------------

/// An input of a validator: a Python value or a JSON value.
#[derive(Debug, Clone, Copy)]
pub enum Input<'a> {
    /// A Python object (`model_validate`).
    Py(&'a Value),
    /// A JSON value (`model_validate_json`).
    Json(&'a JsonValue),
    /// The key of a JSON object (pydantic-core's `impl Input for str`): a string that
    /// strings accept as strict and bools, ints and floats parse as lax, in strict mode too.
    Key(&'a str),
}

impl Input<'_> {
    /// Returns the Python object of the input (`to_object`): a JSON object becomes a dict
    /// (a repeated key keeps its first place and its last value).
    #[must_use]
    pub fn to_value(&self) -> Value {
        match self {
            Self::Py(value) => (*value).clone(),
            Self::Json(json) => json_to_value(json),
            Self::Key(key) => Value::Str((*key).to_owned()),
        }
    }
}

/// Returns the Python object of a JSON value.
#[must_use]
pub fn json_to_value(json: &JsonValue) -> Value {
    match json {
        JsonValue::Null => Value::None,
        JsonValue::Bool(b) => Value::Bool(*b),
        JsonValue::Int(int) => Value::Int(int.clone()),
        JsonValue::Float(float) => Value::Float(*float),
        JsonValue::Str(text) => Value::Str(text.clone()),
        JsonValue::Array(items) => Value::List(items.iter().map(json_to_value).collect()),
        JsonValue::Object(pairs) => {
            let mut dict = Dict::new();
            for (key, value) in pairs {
                dict.insert(Value::Str(key.clone()), json_to_value(value));
            }
            Value::Dict(dict)
        }
    }
}

/// How exactly an input matched its type, for the smart union (`Exactness`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exactness {
    /// A lax conversion.
    Lax,
    /// A strict match that is not the exact type.
    Strict,
    /// The exact type.
    Exact,
}

/// The state of a validation (`ValidationState`).
#[derive(Debug, Clone, Default)]
pub struct State {
    /// The `strict` of the call: overrides the schema where set.
    pub strict: Option<bool>,
    /// The `extra` of the call: overrides the config of every model it validates where set
    /// (`extra_behavior_or`).
    pub extra: Option<crate::schema::Extra>,
    /// The `by_alias` of the call: overrides `validate_by_alias` of every model it
    /// validates where set.
    pub by_alias: Option<bool>,
    /// The `by_name` of the call: overrides `validate_by_name` likewise.
    pub by_name: Option<bool>,
    /// How exactly the input matched so far, where a union asks.
    pub exactness: Option<Exactness>,
    /// The number of fields set by the model last validated, where a union asks.
    pub fields_set_count: Option<usize>,
    /// The field being validated (`ValidationInfo.field_name`).
    pub field_name: Option<String>,
    /// The fields validated so far (`ValidationInfo.data`): the model's own list while a
    /// field validates, shared with each [`Info`] instead of copied.
    pub data: Option<Arc<Vec<(String, Value)>>>,
    /// The input type of the call (`state.extra().input_type`): JSON for
    /// `model_validate_json`, also where a function hands a Python object to the schema
    /// inside it.
    pub input_type: crate::errors::InputType,
}

impl State {
    /// Returns the strictness: the call's where set, else the schema's.
    #[must_use]
    pub fn strict_or(&self, strict: bool) -> bool {
        self.strict.unwrap_or(strict)
    }

    /// Lowers the exactness to `exactness` if it is higher.
    pub fn floor_exactness(&mut self, exactness: Exactness) {
        if let Some(current) = self.exactness
            && exactness < current
        {
            self.exactness = Some(exactness);
        }
    }

    fn info(&self) -> Info {
        Info {
            field_name: self.field_name.clone(),
            data: self.data.as_ref().map(Arc::clone),
        }
    }

    /// Runs `f` with `fields` as `ValidationInfo.data`, lent without a copy: the list moves
    /// into the shared view and back after `f` (copied only where a validator kept the
    /// view, which then keeps what it saw).
    pub(crate) fn with_data<R>(
        &mut self,
        fields: &mut Vec<(String, Value)>,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.data = Some(Arc::new(std::mem::take(fields)));
        let result = f(self);
        if let Some(data) = self.data.take() {
            *fields = Arc::try_unwrap(data).unwrap_or_else(|shared| (*shared).clone());
        }
        result
    }
}

/// What a validator function receives besides its value (`ValidationInfo`).
#[derive(Debug, Clone, Default)]
pub struct Info {
    /// The name of the field, for a field validator.
    pub field_name: Option<String>,
    /// The fields of the model validated before this one, shared with the model being
    /// validated (no copy per validator call).
    pub data: Option<Arc<Vec<(String, Value)>>>,
}

// --------------------------------------------------------------------------------------
// Validator functions
// --------------------------------------------------------------------------------------

/// What a validator function raises, as pydantic-core converts it (`convert_err`).
#[derive(Debug, Clone)]
pub enum FnError {
    /// `ValueError(message)`: becomes a `value_error`.
    Value(String),
    /// `AssertionError(message)`: becomes an `assertion_error`.
    Assertion(String),
    /// A `ValidationError` (from a wrap validator's handler): its line errors.
    Validation(Vec<LineError>),
    /// `PydanticCustomError(type, message)`.
    Custom {
        /// The error type.
        type_name: String,
        /// The message.
        message: String,
    },
    /// `PydanticKnownError(type, ctx)`: an error type of pydantic-core.
    Known(Box<ErrorKind>),
    /// Any other exception: it propagates out of the validation.
    Other(PyErrorValue),
}

impl FnError {
    /// Returns the error as a `ValError` for the input the function received.
    pub(crate) fn into_val_error(self, input: &Value) -> ValError {
        match self {
            Self::Value(message) => ValError::new(
                ErrorKind::new(
                    "value_error",
                    vec![(
                        "error",
                        Value::Exception(PyErrorValue {
                            class: "ValueError".into(),
                            message,
                        }),
                    )],
                ),
                input.clone(),
            ),
            Self::Assertion(message) => ValError::new(
                ErrorKind::new(
                    "assertion_error",
                    vec![(
                        "error",
                        Value::Exception(PyErrorValue {
                            class: "AssertionError".into(),
                            message,
                        }),
                    )],
                ),
                input.clone(),
            ),
            Self::Validation(lines) => ValError::Lines(lines),
            Self::Custom { type_name, message } => {
                ValError::new(ErrorKind::custom(&type_name, &message), input.clone())
            }
            Self::Known(kind) => ValError::new(*kind, input.clone()),
            Self::Other(error) => ValError::Raised(error),
        }
    }
}

/// A validator function of mode before, after or plain.
pub type ValidatorFn = Arc<dyn Fn(&Value, &Info) -> Result<Value, FnError> + Send + Sync>;

/// The `handler` a wrap validator calls: validates a value with the inner schema.
pub struct Handler<'a> {
    call: &'a mut dyn FnMut(&Value) -> ValResult<Value>,
}

impl<'a> Handler<'a> {
    /// Returns a handler that calls `call`.
    pub(crate) fn new(call: &'a mut dyn FnMut(&Value) -> ValResult<Value>) -> Self {
        Self { call }
    }

    /// Validates `value` with the inner schema (`handler(value)`).
    ///
    /// # Errors
    ///
    /// The line errors as a [`FnError::Validation`] (a `ValidationError` raised into the
    /// function), or another exception.
    pub fn call(&mut self, value: &Value) -> Result<Value, FnError> {
        match (self.call)(value) {
            Ok(value) => Ok(value),
            Err(ValError::Lines(lines)) => Err(FnError::Validation(lines)),
            Err(ValError::Raised(error)) => Err(FnError::Other(error)),
        }
    }
}

/// A model validator of mode after that changes the instance in place and returns it
/// (`self.x.append(2); return self`).
pub type InPlaceFn = Arc<dyn Fn(&mut Value, &Info) -> Result<(), FnError> + Send + Sync>;

/// A validator function of mode wrap.
pub type WrapFn =
    Arc<dyn Fn(&Value, &mut Handler<'_>, &Info) -> Result<Value, FnError> + Send + Sync>;

/// A validator of a type that another crate adds (`__get_pydantic_core_schema__`).
pub trait CustomValidator: fmt::Debug + Send + Sync {
    /// The name of the validator, as a union's error location shows it.
    fn name(&self) -> String;
    /// Validates an input.
    ///
    /// # Errors
    ///
    /// The line errors of an invalid input.
    fn validate(&self, input: Input<'_>, state: &mut State) -> ValResult<Value>;
    /// The `type` of the core schema in pydantic (`'uuid'`); the name by default.
    fn schema_type(&self) -> String {
        self.name()
    }
    /// The validator with `strict` set (`Strict()` in `Annotated`), `None` for a schema
    /// without the switch (pydantic raises `RuntimeError` when the class is defined).
    fn with_strict(&self, strict: bool) -> Option<Arc<dyn CustomValidator>> {
        let _ = strict;
        None
    }
}

// --------------------------------------------------------------------------------------
// The core schema
// --------------------------------------------------------------------------------------

/// The bounds of an int schema.
#[derive(Debug, Clone, Default)]
pub struct IntBounds {
    /// `multiple_of`.
    pub multiple_of: Option<Int>,
    /// `le`.
    pub le: Option<Int>,
    /// `lt`.
    pub lt: Option<Int>,
    /// `ge`.
    pub ge: Option<Int>,
    /// `gt`.
    pub gt: Option<Int>,
}

impl IntBounds {
    fn is_empty(&self) -> bool {
        self.multiple_of.is_none()
            && self.le.is_none()
            && self.lt.is_none()
            && self.ge.is_none()
            && self.gt.is_none()
    }
}

/// The bounds of a float schema.
#[derive(Debug, Clone, Default)]
pub struct FloatBounds {
    /// `multiple_of`.
    pub multiple_of: Option<f64>,
    /// `le`.
    pub le: Option<f64>,
    /// `lt`.
    pub lt: Option<f64>,
    /// `ge`.
    pub ge: Option<f64>,
    /// `gt`.
    pub gt: Option<f64>,
}

impl FloatBounds {
    fn is_empty(&self) -> bool {
        self.multiple_of.is_none()
            && self.le.is_none()
            && self.lt.is_none()
            && self.ge.is_none()
            && self.gt.is_none()
    }
}

/// The constraints of a str schema.
#[derive(Debug, Clone, Default)]
pub struct StrConstraints {
    /// `min_length` in characters.
    pub min_length: Option<usize>,
    /// `max_length` in characters.
    pub max_length: Option<usize>,
    /// `pattern`: its text and the compiled expression (Rust `regex`, pydantic-core's
    /// default engine).
    pub pattern: Option<(String, Regex)>,
    /// `strip_whitespace`.
    pub strip_whitespace: bool,
}

impl StrConstraints {
    fn is_empty(&self) -> bool {
        self.min_length.is_none()
            && self.max_length.is_none()
            && self.pattern.is_none()
            && !self.strip_whitespace
    }
}

/// The length bounds of a container.
#[derive(Debug, Clone, Copy, Default)]
pub struct Lengths {
    /// `min_length`.
    pub min_length: Option<usize>,
    /// `max_length`.
    pub max_length: Option<usize>,
}

/// A node of a core schema: one validator of pydantic-core.
#[derive(Clone)]
pub enum CoreSchema {
    /// `any_schema`.
    Any,
    /// `none_schema`.
    None,
    /// `bool_schema`.
    Bool {
        /// `strict`.
        strict: bool,
    },
    /// `int_schema`.
    Int {
        /// `strict`.
        strict: bool,
        /// The bounds.
        bounds: IntBounds,
    },
    /// `float_schema`.
    Float {
        /// `strict`.
        strict: bool,
        /// `allow_inf_nan`.
        allow_inf_nan: bool,
        /// The bounds.
        bounds: FloatBounds,
    },
    /// `str_schema`.
    Str {
        /// `strict`.
        strict: bool,
        /// The constraints.
        constraints: StrConstraints,
    },
    /// `bytes_schema`.
    Bytes {
        /// `strict`.
        strict: bool,
        /// `min_length` and `max_length` (`constrained-bytes`).
        lengths: Lengths,
    },
    /// `literal_schema`: the expected values in order.
    Literal(Vec<Value>),
    /// `enum_schema`.
    Enum {
        /// The class.
        class: Arc<EnumClass>,
        /// `strict`.
        strict: bool,
    },
    /// `nullable_schema`.
    Nullable(Box<CoreSchema>),
    /// `union_schema` in smart mode.
    Union {
        /// The members.
        choices: Vec<CoreSchema>,
        /// `custom_error_type` and `custom_error_message`.
        custom_error: Option<(String, String)>,
        /// `strict`.
        strict: bool,
    },
    /// `tagged_union_schema` with a discriminator key.
    Tagged {
        /// The keys that may hold the tag, tried in order: the field name, then the alias
        /// of the tag field where it has another (`[[kind], [tag]]`).
        discriminator: Vec<String>,
        /// The tags and their schemas, in order.
        choices: Vec<(Value, CoreSchema)>,
    },
    /// `list_schema`.
    List {
        /// The item schema.
        item: Box<CoreSchema>,
        /// The length bounds.
        lengths: Lengths,
        /// `strict`.
        strict: bool,
    },
    /// `tuple_schema`: positional items, the variadic one at `variadic`.
    Tuple {
        /// The item schemas.
        items: Vec<CoreSchema>,
        /// The position of the variadic item.
        variadic: Option<usize>,
        /// The length bounds.
        lengths: Lengths,
        /// `strict`.
        strict: bool,
    },
    /// `set_schema`, or `frozenset_schema` where `frozen`.
    Set {
        /// The item schema.
        item: Box<CoreSchema>,
        /// The length bounds.
        lengths: Lengths,
        /// `strict`.
        strict: bool,
        /// `frozenset_schema`: a `frozenset` is the exact type and the output.
        frozen: bool,
    },
    /// `dict_schema`.
    Dict {
        /// The key schema.
        key: Box<CoreSchema>,
        /// The value schema.
        value: Box<CoreSchema>,
        /// The length bounds.
        lengths: Lengths,
        /// `strict`.
        strict: bool,
    },
    /// `model_schema` of a class, with its model validators.
    Model(Arc<ModelClass>),
    /// `function-before`.
    Before {
        /// The function.
        func: ValidatorFn,
        /// The function's name.
        name: String,
        /// The inner schema.
        inner: Box<CoreSchema>,
    },
    /// `function-after`.
    After {
        /// The function.
        func: ValidatorFn,
        /// The function's name.
        name: String,
        /// The inner schema.
        inner: Box<CoreSchema>,
    },
    /// `function-wrap`.
    Wrap {
        /// The function.
        func: WrapFn,
        /// The function's name.
        name: String,
        /// The inner schema.
        inner: Box<CoreSchema>,
    },
    /// `function-plain`.
    Plain {
        /// The function.
        func: ValidatorFn,
        /// The function's name.
        name: String,
    },
    /// `chain_schema`: each step validates the output of the one before as Python.
    Chain(Vec<CoreSchema>),
    /// `lax_or_strict_schema`.
    LaxOrStrict {
        /// The schema in lax mode.
        lax: Box<CoreSchema>,
        /// The schema in strict mode.
        strict_schema: Box<CoreSchema>,
        /// `strict`.
        strict: bool,
    },
    /// `json_or_python_schema`.
    JsonOrPython {
        /// The schema for JSON input.
        json: Box<CoreSchema>,
        /// The schema for Python input.
        python: Box<CoreSchema>,
    },
    /// `is_instance_schema`: the class name and the test.
    IsInstance {
        /// The class name (`Path`).
        class: String,
        /// `isinstance(value, cls)`.
        check: fn(&Value) -> bool,
    },
    /// A validator another crate adds.
    Custom(Arc<dyn CustomValidator>),
    /// A schema pydantic-core refuses to build (a constraint it cannot convert). It exists
    /// only while a model or an adapter is declared: the declaration raises its
    /// `SchemaError` once pydantic's own checks of the whole declaration have passed.
    Refused(Box<RefusedSchema>),
}

/// A schema with the `SchemaError`s of the constraints pydantic-core refuses in it.
#[derive(Clone)]
pub struct RefusedSchema {
    /// The schema without the refused constraints.
    pub(crate) schema: CoreSchema,
    /// The error of each refused constraint by its key (`""` for the validator itself).
    pub(crate) errors: Vec<(String, PyErrorValue)>,
}

impl fmt::Debug for CoreSchema {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CoreSchema({})", self.name())
    }
}

/// Returns the `repr` of the expected values of a literal (`expected_repr`): `'a' or 'b'`.
fn expected_repr(values: &[Value]) -> String {
    let reprs: Vec<String> = values.iter().map(Value::repr).collect();
    match reprs.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
    }
}

/// `a == b` of two core schemas as pydantic compares their dicts: the same keys with equal
/// values, a function, a class and a validator of another crate by identity.
pub(crate) fn same_schema(a: &CoreSchema, b: &CoreSchema) -> bool {
    fn same_lengths(x: Lengths, y: Lengths) -> bool {
        x.min_length == y.min_length && x.max_length == y.max_length
    }
    fn same_values(x: &[Value], y: &[Value]) -> bool {
        x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
    }
    fn same_all(x: &[CoreSchema], y: &[CoreSchema]) -> bool {
        x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_schema(p, q))
    }
    let same_fn =
        |x: &ValidatorFn, y: &ValidatorFn| std::ptr::addr_eq(Arc::as_ptr(x), Arc::as_ptr(y));
    match (a, b) {
        (CoreSchema::Any, CoreSchema::Any) | (CoreSchema::None, CoreSchema::None) => true,
        (CoreSchema::Bool { strict: x }, CoreSchema::Bool { strict: y }) => x == y,
        (
            CoreSchema::Int {
                strict: s,
                bounds: x,
            },
            CoreSchema::Int {
                strict: t,
                bounds: y,
            },
        ) => {
            s == t
                && x.multiple_of == y.multiple_of
                && x.le == y.le
                && x.lt == y.lt
                && x.ge == y.ge
                && x.gt == y.gt
        }
        (
            CoreSchema::Float {
                strict: s,
                allow_inf_nan: i,
                bounds: x,
            },
            CoreSchema::Float {
                strict: t,
                allow_inf_nan: j,
                bounds: y,
            },
        ) => {
            s == t
                && i == j
                && x.multiple_of == y.multiple_of
                && x.le == y.le
                && x.lt == y.lt
                && x.ge == y.ge
                && x.gt == y.gt
        }
        (
            CoreSchema::Str {
                strict: s,
                constraints: x,
            },
            CoreSchema::Str {
                strict: t,
                constraints: y,
            },
        ) => {
            s == t
                && x.min_length == y.min_length
                && x.max_length == y.max_length
                && x.pattern.as_ref().map(|(text, _)| text)
                    == y.pattern.as_ref().map(|(text, _)| text)
                && x.strip_whitespace == y.strip_whitespace
        }
        (
            CoreSchema::Bytes {
                strict: s,
                lengths: x,
            },
            CoreSchema::Bytes {
                strict: t,
                lengths: y,
            },
        ) => s == t && same_lengths(*x, *y),
        (CoreSchema::Literal(x), CoreSchema::Literal(y)) => same_values(x, y),
        (
            CoreSchema::Enum {
                class: x,
                strict: s,
            },
            CoreSchema::Enum {
                class: y,
                strict: t,
            },
        ) => Arc::ptr_eq(x, y) && s == t,
        (CoreSchema::Nullable(x), CoreSchema::Nullable(y)) => same_schema(x, y),
        (
            CoreSchema::Union {
                choices: x,
                custom_error: e,
                strict: s,
            },
            CoreSchema::Union {
                choices: y,
                custom_error: f,
                strict: t,
            },
        ) => same_all(x, y) && e == f && s == t,
        (
            CoreSchema::Tagged {
                discriminator: d,
                choices: x,
            },
            CoreSchema::Tagged {
                discriminator: e,
                choices: y,
            },
        ) => {
            d == e
                && x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|((p, q), (r, t))| py_eq(p, r) && same_schema(q, t))
        }
        (
            CoreSchema::List {
                item: x,
                lengths: l,
                strict: s,
            },
            CoreSchema::List {
                item: y,
                lengths: m,
                strict: t,
            },
        ) => same_schema(x, y) && same_lengths(*l, *m) && s == t,
        (
            CoreSchema::Tuple {
                items: x,
                variadic: v,
                lengths: l,
                strict: s,
            },
            CoreSchema::Tuple {
                items: y,
                variadic: w,
                lengths: m,
                strict: t,
            },
        ) => same_all(x, y) && v == w && same_lengths(*l, *m) && s == t,
        (
            CoreSchema::Set {
                item: x,
                lengths: l,
                strict: s,
                frozen: f,
            },
            CoreSchema::Set {
                item: y,
                lengths: m,
                strict: t,
                frozen: g,
            },
        ) => same_schema(x, y) && same_lengths(*l, *m) && s == t && f == g,
        (
            CoreSchema::Dict {
                key: k,
                value: x,
                lengths: l,
                strict: s,
            },
            CoreSchema::Dict {
                key: j,
                value: y,
                lengths: m,
                strict: t,
            },
        ) => same_schema(k, j) && same_schema(x, y) && same_lengths(*l, *m) && s == t,
        (CoreSchema::Model(x), CoreSchema::Model(y)) => Arc::ptr_eq(x, y),
        (
            CoreSchema::Before {
                func: f, inner: x, ..
            },
            CoreSchema::Before {
                func: g, inner: y, ..
            },
        )
        | (
            CoreSchema::After {
                func: f, inner: x, ..
            },
            CoreSchema::After {
                func: g, inner: y, ..
            },
        ) => same_fn(f, g) && same_schema(x, y),
        (
            CoreSchema::Wrap {
                func: f, inner: x, ..
            },
            CoreSchema::Wrap {
                func: g, inner: y, ..
            },
        ) => std::ptr::addr_eq(Arc::as_ptr(f), Arc::as_ptr(g)) && same_schema(x, y),
        (CoreSchema::Plain { func: f, .. }, CoreSchema::Plain { func: g, .. }) => same_fn(f, g),
        (CoreSchema::Chain(x), CoreSchema::Chain(y)) => same_all(x, y),
        (
            CoreSchema::LaxOrStrict {
                lax: x,
                strict_schema: p,
                strict: s,
            },
            CoreSchema::LaxOrStrict {
                lax: y,
                strict_schema: q,
                strict: t,
            },
        ) => same_schema(x, y) && same_schema(p, q) && s == t,
        (
            CoreSchema::JsonOrPython { json: x, python: p },
            CoreSchema::JsonOrPython { json: y, python: q },
        ) => same_schema(x, y) && same_schema(p, q),
        (
            CoreSchema::IsInstance { class: x, check: f },
            CoreSchema::IsInstance { class: y, check: g },
        ) => x == y && std::ptr::fn_addr_eq(*f, *g),
        (CoreSchema::Custom(x), CoreSchema::Custom(y)) => {
            std::ptr::addr_eq(Arc::as_ptr(x), Arc::as_ptr(y))
        }
        (CoreSchema::Refused(x), CoreSchema::Refused(y)) => same_schema(&x.schema, &y.schema),
        _ => false,
    }
}

impl CoreSchema {
    /// The `type` of pydantic's core schema (`'function-after'`), as the errors of
    /// `apply_known_metadata` name it.
    #[must_use]
    pub fn schema_type(&self) -> String {
        match self {
            Self::Any => "any",
            Self::None => "none",
            Self::Bool { .. } => "bool",
            Self::Int { .. } => "int",
            Self::Float { .. } => "float",
            Self::Str { .. } => "str",
            Self::Bytes { .. } => "bytes",
            Self::Literal(_) => "literal",
            Self::Enum { .. } => "enum",
            Self::Nullable(_) => "nullable",
            Self::Union { .. } => "union",
            Self::Tagged { .. } => "tagged-union",
            Self::List { .. } => "list",
            Self::Tuple { .. } => "tuple",
            Self::Set { frozen: false, .. } => "set",
            Self::Set { frozen: true, .. } => "frozenset",
            Self::Dict { .. } => "dict",
            Self::Model(_) => "model",
            Self::Before { .. } => "function-before",
            Self::After { .. } => "function-after",
            Self::Wrap { .. } => "function-wrap",
            Self::Plain { .. } => "function-plain",
            Self::Chain(_) => "chain",
            Self::LaxOrStrict { .. } => "lax-or-strict",
            Self::JsonOrPython { .. } => "json-or-python",
            Self::IsInstance { .. } => "is-instance",
            Self::Custom(custom) => return custom.schema_type(),
            Self::Refused(refused) => return refused.schema.schema_type(),
        }
        .into()
    }

    /// Returns the name of the validator (`get_name`), as a union's error location shows it.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::Any => "any".into(),
            Self::None => "none".into(),
            Self::Bool { .. } => "bool".into(),
            Self::Int { bounds, .. } if bounds.is_empty() => "int".into(),
            Self::Int { .. } => "constrained-int".into(),
            Self::Float { bounds, .. } if bounds.is_empty() => "float".into(),
            Self::Float { .. } => "constrained-float".into(),
            Self::Str { constraints, .. } if constraints.is_empty() => "str".into(),
            Self::Str { .. } => "constrained-str".into(),
            Self::Bytes { lengths, .. }
                if lengths.min_length.is_some() || lengths.max_length.is_some() =>
            {
                "constrained-bytes".into()
            }
            Self::Bytes { .. } => "bytes".into(),
            Self::Literal(values) => format!(
                "literal[{}]",
                values.iter().map(Value::repr).collect::<Vec<_>>().join(",")
            ),
            Self::Enum { class, .. } => {
                let kind = match class.kind {
                    EnumKind::Plain => "enum",
                    EnumKind::StrEnum | EnumKind::StrMixin => "str-enum",
                    EnumKind::IntMixin | EnumKind::IntEnum => "int-enum",
                };
                format!("{kind}[{}]", class.name)
            }
            Self::Nullable(inner) => format!("nullable[{}]", inner.name()),
            Self::Union { choices, .. } => format!(
                "union[{}]",
                choices.iter().map(Self::name).collect::<Vec<_>>().join(",")
            ),
            Self::Tagged { choices, .. } => format!(
                "tagged-union[{}]",
                choices
                    .iter()
                    .map(|(_, schema)| schema.name())
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::List { item, .. } => format!("list[{}]", item.name()),
            Self::Tuple {
                items, variadic, ..
            } => {
                let mut names: Vec<String> = items.iter().map(Self::name).collect();
                if let Some(position) = variadic {
                    names.insert(position + 1, "...".into());
                }
                format!("tuple[{}]", names.join(", "))
            }
            Self::Set { item, frozen, .. } => format!(
                "{}[{}]",
                if *frozen { "frozenset" } else { "set" },
                item.name()
            ),
            Self::Dict { key, value, .. } => format!("dict[{},{}]", key.name(), value.name()),
            // Before validators are inside of the model schema.
            Self::Model(class) => {
                class
                    .model_validators
                    .iter()
                    .fold(class.name.clone(), |inner, validator| {
                        let name = &validator.name;
                        match validator.func {
                            ModelValidatorFn::Before(_) => inner,
                            ModelValidatorFn::After(_) | ModelValidatorFn::AfterInPlace(_) => {
                                format!("function-after[{name}(), {inner}]")
                            }
                            ModelValidatorFn::Wrap(_) => format!("function-wrap[{name}()]"),
                        }
                    })
            }
            Self::Before { name, inner, .. } => {
                format!("function-before[{name}(), {}]", inner.name())
            }
            Self::After { name, inner, .. } => {
                format!("function-after[{name}(), {}]", inner.name())
            }
            Self::Wrap { name, .. } => format!("function-wrap[{name}()]"),
            Self::Plain { name, .. } => format!("function-plain[{name}()]"),
            Self::Chain(steps) => format!(
                "chain[{}]",
                steps.iter().map(Self::name).collect::<Vec<_>>().join(",")
            ),
            Self::LaxOrStrict {
                lax, strict_schema, ..
            } => format!(
                "lax-or-strict[lax={},strict={}]",
                lax.name(),
                strict_schema.name()
            ),
            Self::JsonOrPython { json, python } => format!(
                "json-or-python[json={},python={}]",
                json.name(),
                python.name()
            ),
            Self::IsInstance { class, .. } => format!("is-instance[{class}]"),
            Self::Custom(custom) => custom.name(),
            Self::Refused(refused) => refused.schema.name(),
        }
    }
}

// --------------------------------------------------------------------------------------
// Validation
// --------------------------------------------------------------------------------------

fn error(type_name: &str, input: Input<'_>) -> ValError {
    ValError::new(ErrorKind::simple(type_name), input.to_value())
}

/// Validates an input against a core schema.
///
/// # Errors
///
/// The line errors of an invalid input, or an exception a validator function raised.
pub fn validate(schema: &CoreSchema, input: Input<'_>, state: &mut State) -> ValResult<Value> {
    match schema {
        CoreSchema::Any => {
            state.floor_exactness(Exactness::Strict);
            Ok(input.to_value())
        }
        CoreSchema::None => match input {
            Input::Py(Value::None) | Input::Json(JsonValue::Null) => Ok(Value::None),
            _ => Err(error("none_required", input)),
        },
        CoreSchema::Bool { strict } => {
            let (value, exactness) = validate_bool(input, state.strict_or(*strict))?;
            state.floor_exactness(exactness);
            Ok(Value::Bool(value))
        }
        CoreSchema::Int { strict, bounds } => {
            let (int, exactness) = validate_int(input, state.strict_or(*strict))?;
            state.floor_exactness(exactness);
            check_int_bounds(&int, bounds, input)?;
            Ok(Value::Int(int))
        }
        CoreSchema::Float {
            strict,
            allow_inf_nan,
            bounds,
        } => {
            let (float, exactness) = validate_float(input, state.strict_or(*strict))?;
            state.floor_exactness(exactness);
            if !allow_inf_nan && !float.is_finite() {
                return Err(error("finite_number", input));
            }
            check_float_bounds(float, bounds, input)?;
            Ok(Value::Float(float))
        }
        CoreSchema::Str {
            strict,
            constraints,
        } => {
            let (text, exactness) = validate_str(input, state.strict_or(*strict))?;
            state.floor_exactness(exactness);
            check_str(text, constraints, input).map(Value::Str)
        }
        CoreSchema::Bytes { strict, lengths } => {
            let (bytes, exactness) = validate_bytes(input, state.strict_or(*strict))?;
            state.floor_exactness(exactness);
            check_bytes_length(bytes.len(), lengths, input)?;
            Ok(Value::Bytes(bytes))
        }
        CoreSchema::Literal(expected) => match literal_lookup(expected, input)? {
            Some(value) => Ok(value),
            None => Err(ValError::new(
                ErrorKind::new(
                    "literal_error",
                    vec![("expected", Value::Str(expected_repr(expected)))],
                ),
                input.to_value(),
            )),
        },
        CoreSchema::Enum { class, strict } => validate_enum(class, *strict, input, state),
        CoreSchema::Nullable(inner) => match input {
            Input::Py(Value::None) | Input::Json(JsonValue::Null) => Ok(Value::None),
            _ => validate(inner, input, state),
        },
        CoreSchema::Union {
            choices,
            custom_error,
            strict,
        } => validate_union(choices, custom_error.as_ref(), *strict, input, state),
        CoreSchema::Tagged {
            discriminator,
            choices,
        } => validate_tagged(discriminator, choices, input, state),
        CoreSchema::List {
            item,
            lengths,
            strict,
        } => {
            let mut pairs = Vec::new();
            let (items, exact) = sequence(
                input,
                state.strict_or(*strict),
                SequenceKind::List,
                &mut pairs,
            )?;
            if !exact {
                state.floor_exactness(Exactness::Lax);
            }
            let output = validate_list_items(&items, item, lengths.max_length, input, state)?;
            check_min_length(output.len(), lengths.min_length, "List", input)?;
            Ok(Value::List(output))
        }
        CoreSchema::Tuple {
            items,
            variadic,
            lengths,
            strict,
        } => validate_tuple(items, *variadic, *lengths, *strict, input, state),
        CoreSchema::Set {
            item,
            lengths,
            strict,
            frozen,
        } => {
            let mut pairs = Vec::new();
            let (kind, field_type) = if *frozen {
                (SequenceKind::FrozenSet, "Frozenset")
            } else {
                (SequenceKind::Set, "Set")
            };
            let (items, exact) = sequence(input, state.strict_or(*strict), kind, &mut pairs)?;
            if !exact {
                state.floor_exactness(Exactness::Lax);
            }
            let output =
                validate_set_items(&items, item, lengths.max_length, field_type, input, state)?;
            check_min_length(output.len(), lengths.min_length, field_type, input)?;
            Ok(if *frozen {
                Value::FrozenSet(output)
            } else {
                Value::Set(output)
            })
        }
        CoreSchema::Dict {
            key,
            value,
            lengths,
            strict,
        } => {
            // A mapping that is not a dict is lax; this crate's values hold no other mapping.
            let _ = strict;
            validate_dict(key, value, *lengths, input, state)
        }
        CoreSchema::Model(class) => crate::model::validate_model(class, input, state),
        CoreSchema::Before { func, inner, .. } => {
            let value = input.to_value();
            let output = func(&value, &state.info()).map_err(|e| e.into_val_error(&value))?;
            validate(inner, Input::Py(&output), state)
        }
        CoreSchema::After { func, inner, .. } => {
            let output = validate(inner, input, state)?;
            func(&output, &state.info()).map_err(|e| e.into_val_error(&input.to_value()))
        }
        CoreSchema::Wrap { func, inner, .. } => {
            let value = input.to_value();
            let info = state.info();
            let mut call = |inner_value: &Value| validate(inner, Input::Py(inner_value), state);
            let mut handler = Handler { call: &mut call };
            func(&value, &mut handler, &info).map_err(|e| e.into_val_error(&value))
        }
        CoreSchema::Plain { func, .. } => {
            let value = input.to_value();
            func(&value, &state.info()).map_err(|e| e.into_val_error(&value))
        }
        CoreSchema::Chain(steps) => {
            let Some((first, rest)) = steps.split_first() else {
                return Ok(input.to_value());
            };
            let mut value = validate(first, input, state)?;
            for step in rest {
                value = validate(step, Input::Py(&value), state)?;
            }
            Ok(value)
        }
        CoreSchema::LaxOrStrict {
            lax,
            strict_schema,
            strict,
        } => {
            if state.strict_or(*strict) {
                validate(strict_schema, input, state)
            } else {
                // In a smart union the strict schema is tried first and preferred; failing
                // it makes the result lax (`LaxOrStrictValidator.validate`).
                if state.exactness.is_some() {
                    if let Ok(success) = validate(strict_schema, input, state) {
                        return Ok(success);
                    }
                    state.floor_exactness(Exactness::Lax);
                }
                validate(lax, input, state)
            }
        }
        CoreSchema::JsonOrPython { json, python } => match state.input_type {
            crate::errors::InputType::Json => validate(json, input, state),
            crate::errors::InputType::Python => validate(python, input, state),
        },
        CoreSchema::IsInstance { class, check } => match input {
            Input::Py(value) if check(value) => Ok((*value).clone()),
            Input::Py(_) => Err(ValError::new(
                ErrorKind::new("is_instance_of", vec![("class", Value::Str(class.clone()))]),
                input.to_value(),
            )),
            Input::Json(_) | Input::Key(_) => Err(ValError::Raised(PyErrorValue {
                class: "SchemaError".into(),
                message: "Cannot check `isinstance` when validating from json".into(),
            })),
        },
        CoreSchema::Custom(custom) => custom.validate(input, state),
        // A declaration with a refused schema raises; none is validated.
        CoreSchema::Refused(refused) => validate(&refused.schema, input, state),
    }
}

// --------------------------------------------------------------------------------------
// Scalars: the tables of input_python.rs, input_json.rs and input/shared.rs
// --------------------------------------------------------------------------------------

/// `str_as_bool`.
fn str_as_bool(text: &str) -> Option<bool> {
    let any = |words: &[&str]| words.iter().any(|w| text.eq_ignore_ascii_case(w));
    if text == "0" || any(&["f", "n", "no", "off", "false"]) {
        Some(false)
    } else if text == "1" || any(&["t", "y", "on", "yes", "true"]) {
        Some(true)
    } else {
        None
    }
}

/// `strip_underscores`.
fn strip_underscores(text: &str) -> Option<String> {
    if text.starts_with('_') || text.ends_with('_') || !text.contains('_') || text.contains("__") {
        None
    } else {
        Some(text.replace('_', ""))
    }
}

/// `strip_leading_zeros`.
fn strip_leading_zeros(text: &str) -> Option<&str> {
    let mut chars = text.char_indices();
    match chars.next() {
        Some((_, '0')) => {}
        Some((_, c)) if c.is_ascii_digit() || c == '-' => return Some(text),
        _ => return None,
    }
    for (index, c) in chars {
        match c {
            '0' | '_' => {}
            '1'..='9' | '-' => return Some(&text[index..]),
            '.' => return Some(&text[index - 1..]),
            _ => return None,
        }
    }
    Some(&text[text.len() - 1..])
}

/// `clean_int_str`.
fn clean_int_str(original: &str) -> Option<String> {
    let len_before = original.len();
    let mut text = original.trim();
    if let Some(suffix) = text.strip_prefix('+') {
        if suffix.starts_with('-') {
            return None;
        }
        text = suffix;
    }
    let mut negative = false;
    if let Some(suffix) = text.strip_prefix('-') {
        if suffix.starts_with('-') || suffix.starts_with('+') {
            return None;
        }
        negative = true;
        text = suffix;
    }
    text = strip_leading_zeros(text)?;
    if let Some(dot) = text.find('.') {
        let decimals = &text[dot + 1..];
        if !decimals.is_empty() && decimals.chars().all(|c| c == '0') {
            text = &text[..dot];
        }
    }
    let sign = if negative { "-" } else { "" };
    if let Some(stripped) = strip_underscores(text) {
        return Some(format!("{sign}{stripped}"));
    }
    if len_before == text.len() {
        return None;
    }
    Some(format!("{sign}{text}"))
}

/// `str_as_int`.
fn str_as_int(text: &str, input: Input<'_>) -> ValResult<Int> {
    match number_int(text) {
        Ok(int) => return Ok(int),
        Err(true) => return Err(error("int_parsing_size", input)),
        Err(false) => {}
    }
    match clean_int_str(text) {
        Some(cleaned) => number_int(&cleaned).map_err(|_| error("int_parsing", input)),
        None => Err(error("int_parsing", input)),
    }
}

/// Parses a float as Rust's `str::parse::<f64>` does.
fn parse_f64(text: &str) -> Option<f64> {
    text.parse::<f64>().ok()
}

/// `str_as_float`.
fn str_as_float(text: &str, input: Input<'_>) -> ValResult<f64> {
    match parse_f64(text.trim()) {
        Some(float) => Ok(float),
        None => strip_underscores(text)
            .and_then(|stripped| parse_f64(&stripped))
            .ok_or_else(|| error("float_parsing", input)),
    }
}

/// `float_as_int`.
#[allow(
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "pydantic-core compares with the floats of i64::MIN and i64::MAX"
)]
fn float_as_int(float: f64, input: Input<'_>) -> ValResult<Int> {
    if float.is_infinite() || float.is_nan() {
        Err(error("finite_number", input))
    } else if float % 1.0 != 0.0 {
        Err(error("int_from_float", input))
    } else if (i64::MIN as f64) < float && float < (i64::MAX as f64) {
        Ok(int_of_whole_float(float))
    } else {
        Err(error("int_parsing_size", input))
    }
}

/// `maybe_as_string` of a Python value: a `str` (or subclass) or the UTF-8 text of `bytes`.
fn py_maybe_string<'a>(
    value: &'a Value,
    unicode_error: &str,
    input: Input<'_>,
) -> ValResult<Option<std::borrow::Cow<'a, str>>> {
    if let Some(text) = value.as_str_like() {
        return Ok(Some(std::borrow::Cow::Borrowed(text)));
    }
    if let Value::Bytes(bytes) = value {
        return match std::str::from_utf8(bytes) {
            Ok(text) => Ok(Some(std::borrow::Cow::Borrowed(text))),
            Err(_) => Err(error(unicode_error, input)),
        };
    }
    Ok(None)
}

/// `float(value)` of a Python object with `__float__`: `None` where Python raises.
fn py_extract_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        Value::Int(int) => int.to_f64(),
        Value::Enum(member) if member.class.kind.is_int() => py_extract_f64(member.value()),
        _ => None,
    }
}

/// `int(value)` of a Python `int` or `int` subclass that fits 64 bits (`extract_i64`).
fn py_extract_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Int(Int::Small(small)) => Some(*small),
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Enum(member) if member.class.kind.is_int() => py_extract_i64(member.value()),
        _ => None,
    }
}

/// `validate_bool`.
fn validate_bool(input: Input<'_>, strict: bool) -> ValResult<(bool, Exactness)> {
    match input {
        Input::Py(value) => {
            if let Value::Bool(b) = value {
                return Ok((*b, Exactness::Exact));
            }
            if !strict {
                if let Some(text) = py_maybe_string(value, "bool_parsing", input)? {
                    return str_as_bool(&text)
                        .map(|b| (b, Exactness::Lax))
                        .ok_or_else(|| error("bool_parsing", input));
                } else if let Some(int) = py_extract_i64(value) {
                    return int_as_bool(int, input).map(|b| (b, Exactness::Lax));
                } else if let Some(float) = py_extract_f64(value)
                    && let Ok(int) = float_as_int(float, input)
                {
                    return match int.as_i64() {
                        Some(0) => Ok((false, Exactness::Lax)),
                        Some(1) => Ok((true, Exactness::Lax)),
                        _ => Err(error("bool_parsing", input)),
                    };
                }
            }
            Err(error("bool_type", input))
        }
        Input::Json(json) => match json {
            JsonValue::Bool(b) => Ok((*b, Exactness::Exact)),
            JsonValue::Str(text) if !strict => str_as_bool(text)
                .map(|b| (b, Exactness::Lax))
                .ok_or_else(|| error("bool_parsing", input)),
            JsonValue::Int(Int::Small(int)) if !strict => {
                int_as_bool(*int, input).map(|b| (b, Exactness::Lax))
            }
            JsonValue::Float(float) if !strict => match float_as_int(*float, input) {
                Ok(int) => match int.as_i64() {
                    Some(0) => Ok((false, Exactness::Lax)),
                    Some(1) => Ok((true, Exactness::Lax)),
                    _ => Err(error("bool_parsing", input)),
                },
                Err(_) => Err(error("bool_type", input)),
            },
            _ => Err(error("bool_type", input)),
        },
        Input::Key(text) => str_as_bool(text)
            .map(|b| (b, Exactness::Lax))
            .ok_or_else(|| error("bool_parsing", input)),
    }
}

/// `int_as_bool`.
fn int_as_bool(int: i64, input: Input<'_>) -> ValResult<bool> {
    match int {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(error("bool_parsing", input)),
    }
}

/// The int of `value` as lax int validation takes it (`Int`'s `FromPyObject` of
/// pydantic-core, which converts the bounds of an int schema), `None` where it fails.
pub(crate) fn lax_int(value: &Value) -> Option<Int> {
    validate_int(Input::Py(value), false)
        .ok()
        .map(|(int, _)| int)
}

/// `validate_int`.
fn validate_int(input: Input<'_>, strict: bool) -> ValResult<(Int, Exactness)> {
    match input {
        Input::Py(value) => {
            match value {
                Value::Int(int) => return Ok((int.clone(), Exactness::Exact)),
                Value::Bool(b) => {
                    if strict {
                        return Err(error("int_type", input));
                    }
                    return Ok((Int::Small(i64::from(*b)), Exactness::Lax));
                }
                Value::Enum(member) if member.class.kind.is_int() => {
                    if let Value::Int(int) = member.value() {
                        return Ok((int.clone(), Exactness::Strict));
                    }
                }
                _ => {}
            }
            if !strict {
                if let Some(text) = py_maybe_string(value, "int_parsing", input)? {
                    return str_as_int(&text, input).map(|i| (i, Exactness::Lax));
                }
                if let Value::Float(float) = value {
                    return float_as_int(*float, input).map(|i| (i, Exactness::Lax));
                }
                if let Some(float) = py_extract_f64(value) {
                    return float_as_int(float, input).map(|i| (i, Exactness::Lax));
                }
                if let Value::Enum(member) = value
                    && let Value::Int(int) = member.value()
                {
                    return Ok((int.clone(), Exactness::Lax));
                }
            }
            Err(error("int_type", input))
        }
        Input::Json(json) => match json {
            JsonValue::Int(int) => Ok((int.clone(), Exactness::Exact)),
            JsonValue::Bool(b) if !strict => Ok((Int::Small(i64::from(*b)), Exactness::Lax)),
            JsonValue::Float(float) if !strict => {
                float_as_int(*float, input).map(|i| (i, Exactness::Lax))
            }
            JsonValue::Str(text) if !strict => str_as_int(text, input).map(|i| (i, Exactness::Lax)),
            _ => Err(error("int_type", input)),
        },
        Input::Key(text) => str_as_int(text, input).map(|i| (i, Exactness::Lax)),
    }
}

/// `validate_float`.
fn validate_float(input: Input<'_>, strict: bool) -> ValResult<(f64, Exactness)> {
    match input {
        Input::Py(value) => {
            if let Value::Float(float) = value {
                return Ok((*float, Exactness::Exact));
            }
            if !strict && let Some(text) = py_maybe_string(value, "float_parsing", input)? {
                return str_as_float(&text, input).map(|f| (f, Exactness::Lax));
            }
            if let Some(float) = py_extract_f64(value) {
                if let Value::Bool(_) = value {
                    if strict {
                        return Err(error("float_type", input));
                    }
                    return Ok((float, Exactness::Lax));
                }
                return Ok((float, Exactness::Strict));
            }
            Err(error("float_type", input))
        }
        Input::Json(json) => match json {
            JsonValue::Float(float) => Ok((*float, Exactness::Exact)),
            JsonValue::Int(int) => Ok((int.to_f64_saturating(), Exactness::Strict)),
            JsonValue::Bool(b) if !strict => Ok((if *b { 1.0 } else { 0.0 }, Exactness::Lax)),
            JsonValue::Str(text) if !strict => {
                str_as_float(text, input).map(|f| (f, Exactness::Lax))
            }
            _ => Err(error("float_type", input)),
        },
        Input::Key(text) => str_as_float(text, input).map(|f| (f, Exactness::Lax)),
    }
}

/// `validate_str` (`coerce_numbers_to_str` off).
fn validate_str(input: Input<'_>, strict: bool) -> ValResult<(String, Exactness)> {
    match input {
        Input::Py(value) => {
            if let Value::Str(text) = value {
                return Ok((text.clone(), Exactness::Exact));
            }
            if let Some(text) = value.as_str_like() {
                return Ok((text.to_owned(), Exactness::Strict));
            }
            if !strict {
                if let Value::Bytes(bytes) = value {
                    return match std::str::from_utf8(bytes) {
                        Ok(text) => Ok((text.to_owned(), Exactness::Lax)),
                        Err(_) => Err(error("string_unicode", input)),
                    };
                }
                if let Value::Enum(member) = value {
                    return Ok((member.value().str(), Exactness::Lax));
                }
            }
            Err(error("string_type", input))
        }
        Input::Json(JsonValue::Str(text)) => Ok((text.clone(), Exactness::Strict)),
        Input::Key(text) => Ok((text.to_owned(), Exactness::Strict)),
        Input::Json(_) => Err(error("string_type", input)),
    }
}

/// `validate_bytes` (`val_json_bytes` utf8).
/// The lengths of `BytesConstrainedValidator`.
fn check_bytes_length(length: usize, lengths: &Lengths, input: Input<'_>) -> ValResult<()> {
    let bound = |name: &'static str, key: &'static str, limit: usize| {
        Err(ValError::new(
            ErrorKind::new(name, vec![(key, count_value(limit))]),
            input.to_value(),
        ))
    };
    if let Some(min_length) = lengths.min_length
        && length < min_length
    {
        return bound("bytes_too_short", "min_length", min_length);
    }
    if let Some(max_length) = lengths.max_length
        && length > max_length
    {
        return bound("bytes_too_long", "max_length", max_length);
    }
    Ok(())
}

fn validate_bytes(input: Input<'_>, strict: bool) -> ValResult<(Vec<u8>, Exactness)> {
    match input {
        Input::Py(Value::Bytes(bytes)) => Ok((bytes.clone(), Exactness::Exact)),
        Input::Py(value) => {
            if !strict && let Some(text) = value.as_str_like() {
                return Ok((text.as_bytes().to_vec(), Exactness::Lax));
            }
            Err(error("bytes_type", input))
        }
        Input::Json(JsonValue::Str(text)) => Ok((text.as_bytes().to_vec(), Exactness::Strict)),
        Input::Key(text) => Ok((text.as_bytes().to_vec(), Exactness::Strict)),
        Input::Json(_) => Err(error("bytes_type", input)),
    }
}

/// The constraints of a constrained int, in pydantic-core's order.
fn check_int_bounds(int: &Int, bounds: &IntBounds, input: Input<'_>) -> ValResult<()> {
    let fail = |type_name: &str, key: &str, bound: &Int| {
        Err(ValError::new(
            ErrorKind::new(type_name, vec![(key, Value::Int(bound.clone()))]),
            input.to_value(),
        ))
    };
    if let Some(multiple_of) = &bounds.multiple_of
        && !int.rem(multiple_of).is_zero()
    {
        return fail("multiple_of", "multiple_of", multiple_of);
    }
    if let Some(le) = &bounds.le
        && int > le
    {
        return fail("less_than_equal", "le", le);
    }
    if let Some(lt) = &bounds.lt
        && int >= lt
    {
        return fail("less_than", "lt", lt);
    }
    if let Some(ge) = &bounds.ge
        && int < ge
    {
        return fail("greater_than_equal", "ge", ge);
    }
    if let Some(gt) = &bounds.gt
        && int <= gt
    {
        return fail("greater_than", "gt", gt);
    }
    Ok(())
}

/// The constraints of a constrained float, in pydantic-core's order.
#[allow(
    clippy::disallowed_methods,
    reason = "pydantic-core rounds the quotient of multiple_of with f64::round"
)]
fn check_float_bounds(float: f64, bounds: &FloatBounds, input: Input<'_>) -> ValResult<()> {
    use std::cmp::Ordering;
    let fail = |type_name: &str, key: &str, bound: f64| {
        Err(ValError::new(
            ErrorKind::new(type_name, vec![(key, Value::Float(bound))]),
            input.to_value(),
        ))
    };
    if let Some(multiple_of) = bounds.multiple_of {
        let rounded = (float / multiple_of).round();
        let diff = (float - rounded * multiple_of).abs();
        if diff > 1e-9 {
            return fail("multiple_of", "multiple_of", multiple_of);
        }
    }
    if let Some(le) = bounds.le
        && !matches!(
            float.partial_cmp(&le),
            Some(Ordering::Less | Ordering::Equal)
        )
    {
        return fail("less_than_equal", "le", le);
    }
    if let Some(lt) = bounds.lt
        && !matches!(float.partial_cmp(&lt), Some(Ordering::Less))
    {
        return fail("less_than", "lt", lt);
    }
    if let Some(ge) = bounds.ge
        && !matches!(
            float.partial_cmp(&ge),
            Some(Ordering::Greater | Ordering::Equal)
        )
    {
        return fail("greater_than_equal", "ge", ge);
    }
    if let Some(gt) = bounds.gt
        && !matches!(float.partial_cmp(&gt), Some(Ordering::Greater))
    {
        return fail("greater_than", "gt", gt);
    }
    Ok(())
}

/// The constraints of a constrained str (`StrConstrainedValidator`).
fn check_str(text: String, constraints: &StrConstraints, input: Input<'_>) -> ValResult<String> {
    if constraints.is_empty() {
        return Ok(text);
    }
    let text = if constraints.strip_whitespace {
        text.trim().to_owned()
    } else {
        text
    };
    let length = text.chars().count();
    let as_count = |count: usize| Value::Int(Int::Small(i64::try_from(count).unwrap_or(i64::MAX)));
    if let Some(min_length) = constraints.min_length
        && length < min_length
    {
        return Err(ValError::new(
            ErrorKind::new(
                "string_too_short",
                vec![("min_length", as_count(min_length))],
            ),
            input.to_value(),
        ));
    }
    if let Some(max_length) = constraints.max_length
        && length > max_length
    {
        return Err(ValError::new(
            ErrorKind::new(
                "string_too_long",
                vec![("max_length", as_count(max_length))],
            ),
            input.to_value(),
        ));
    }
    if let Some((pattern, regex)) = &constraints.pattern
        && !regex.is_match(&text)
    {
        return Err(ValError::new(
            ErrorKind::new(
                "string_pattern_mismatch",
                vec![("pattern", Value::Str(pattern.clone()))],
            ),
            input.to_value(),
        ));
    }
    Ok(text)
}

// --------------------------------------------------------------------------------------
// Literals and enums
// --------------------------------------------------------------------------------------

/// `LiteralLookup.validate`: the expected value an input matches.
fn literal_lookup(expected: &[Value], input: Input<'_>) -> ValResult<Option<Value>> {
    // expected_bool
    if expected.iter().any(|v| matches!(v, Value::Bool(_)))
        && let Ok((b, _)) = validate_bool(input, true)
        && let Some(found) = expected
            .iter()
            .find(|v| matches!(v, Value::Bool(x) if *x == b))
    {
        return Ok(Some(found.clone()));
    }
    let is_exact_small_int = |v: &Value| matches!(v, Value::Int(Int::Small(_)));
    // expected_int: `exact_int` then `into_i64`, which fails on an int beyond 64 bits.
    let exact_int = match input {
        Input::Py(Value::Int(int)) | Input::Json(JsonValue::Int(int)) => Some(int),
        _ => None,
    };
    if expected.iter().any(is_exact_small_int)
        && let Some(int) = exact_int
    {
        let Some(int) = int.as_i64() else {
            return Err(error("int_parsing_size", input));
        };
        if let Some(found) = expected
            .iter()
            .rev()
            .find(|v| matches!(v, Value::Int(Int::Small(x)) if *x == int))
        {
            return Ok(Some(found.clone()));
        }
    }
    // expected_str
    let exact_str = match input {
        Input::Py(Value::Str(text)) | Input::Json(JsonValue::Str(text)) => Some(text.as_str()),
        Input::Key(text) => Some(text),
        _ => None,
    };
    if let Some(text) = exact_str
        && let Some(found) = expected
            .iter()
            .rev()
            .find(|v| matches!(v, Value::Str(x) if x == text))
    {
        return Ok(Some(found.clone()));
    }
    let value = input.to_value();
    let hashable = !matches!(
        value,
        Value::List(_) | Value::Dict(_) | Value::Set(_) | Value::Model(_)
    );
    // expected_py_dict: bools, big ints and other hashable values; a later equal key keeps
    // the first key and takes the later position.
    let in_py_dict = |v: &Value| {
        matches!(v, Value::Bool(_) | Value::Int(Int::Big(_)))
            || !(is_exact_small_int(v) || matches!(v, Value::Str(_) | Value::Bool(_)))
    };
    if hashable && let Some(found) = dict_lookup(expected, &value, in_py_dict) {
        return Ok(Some(found));
    }
    // expected_py_primitives: bools, small ints and strs.
    let primitive =
        |v: &Value| is_exact_small_int(v) || matches!(v, Value::Str(_) | Value::Bool(_));
    if hashable {
        return Ok(dict_lookup(expected, &value, primitive));
    }
    Ok(None)
}

/// Looks `value` up in a Python dict built from the expected values that `member` selects,
/// each mapped to its position: an equal later value overwrites the position.
fn dict_lookup(
    expected: &[Value],
    value: &Value,
    member: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let mut keys: Vec<(Value, usize)> = Vec::new();
    for (position, candidate) in expected.iter().enumerate() {
        if !member(candidate) {
            continue;
        }
        match keys.iter_mut().find(|(key, _)| py_eq(key, candidate)) {
            Some(entry) => entry.1 = position,
            None => keys.push((candidate.clone(), position)),
        }
    }
    keys.iter()
        .find(|(key, _)| py_eq(key, value))
        .map(|(_, position)| expected[*position].clone())
}

fn validate_enum(
    class: &Arc<EnumClass>,
    strict: bool,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    if let Input::Py(Value::Enum(member)) = input
        && Arc::ptr_eq(&member.class, class)
    {
        return Ok(Value::Enum(member.clone()));
    }
    let strict = state.strict_or(strict);
    if strict && state.input_type == crate::errors::InputType::Python {
        return Err(ValError::new(
            ErrorKind::new(
                "is_instance_of",
                vec![("class", Value::Str(class.name.clone()))],
            ),
            input.to_value(),
        ));
    }
    state.floor_exactness(Exactness::Lax);
    let members = class.all_members();
    let values: Vec<Value> = class.members.iter().map(|(_, v)| v.clone()).collect();
    let by_value = |found: &Value| {
        members
            .iter()
            .zip(&values)
            .find(|(_, v)| py_eq(v, found))
            .map(|(member, _)| Value::Enum(member.clone()))
    };
    let lookup_str = |strict: bool| -> Option<Value> {
        let (text, _) = validate_str(input, strict).ok()?;
        members
            .iter()
            .zip(&values)
            .rev()
            .find(|(_, v)| matches!(v, Value::Str(s) if *s == text))
            .map(|(member, _)| Value::Enum(member.clone()))
    };
    // `LiteralLookup::validate_int`: an input that is no int is not found; an int beyond
    // `i64` raises `int_parsing_size` of the converted int (`EitherInt::into_i64`), so the
    // string "9223372036854775808" shows as the int.
    let lookup_int = |strict: bool| -> ValResult<Option<Value>> {
        let Ok((converted, _)) = validate_int(input, strict) else {
            return Ok(None);
        };
        let Some(int) = converted.as_i64() else {
            return Err(ValError::new(
                ErrorKind::simple("int_parsing_size"),
                Value::Int(converted),
            ));
        };
        Ok(members
            .iter()
            .zip(&values)
            .rev()
            .find(|(_, v)| matches!(v, Value::Int(Int::Small(x)) if *x == int))
            .map(|(member, _)| Value::Enum(member.clone())))
    };
    let found = match class.kind {
        EnumKind::StrEnum | EnumKind::StrMixin => lookup_str(strict),
        EnumKind::IntMixin | EnumKind::IntEnum => lookup_int(strict)?,
        EnumKind::Plain => match literal_lookup(&values, input)? {
            Some(found) => by_value(&found),
            None if !strict => match input {
                Input::Py(value) if value.as_str_like().is_some() => lookup_str(false),
                Input::Py(Value::Int(_) | Value::Bool(_) | Value::Float(_)) => lookup_int(false)?,
                Input::Py(Value::Enum(member)) if member.class.kind.is_int() => lookup_int(false)?,
                _ => None,
            },
            None => None,
        },
    };
    // The fall back to calling the class: `Priority(2.0)` finds the member whose value
    // equals the input.
    found
        .or_else(|| by_value(&input.to_value()))
        .ok_or_else(|| {
            ValError::new(
                ErrorKind::new(
                    "enum",
                    vec![("expected", Value::Str(expected_repr(&values)))],
                ),
                input.to_value(),
            )
        })
}

/// Returns `member.value` (the after validator of `use_enum_values`).
#[must_use]
pub fn enum_value(value: &Value) -> Value {
    match value {
        Value::Enum(EnumMember { class, index }) => class.members[*index].1.clone(),
        other => other.clone(),
    }
}

// --------------------------------------------------------------------------------------
// Unions
// --------------------------------------------------------------------------------------

fn validate_union(
    choices: &[CoreSchema],
    custom_error: Option<&(String, String)>,
    strict: bool,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let old_exactness = state.exactness;
    let old_fields_set_count = state.fields_set_count;
    let old_strict = state.strict;
    let strict = state.strict_or(strict);
    let mut errors: Vec<LineError> = Vec::new();
    let mut best: Option<(Value, Exactness, Option<usize>)> = None;
    for choice in choices {
        if strict {
            state.strict = Some(true);
        }
        state.exactness = Some(Exactness::Exact);
        state.fields_set_count = None;
        let result = validate(choice, input, state);
        state.strict = old_strict;
        match result {
            Ok(success) => match (state.exactness, state.fields_set_count) {
                (Some(Exactness::Exact), None) => {
                    state.exactness = old_exactness;
                    state.fields_set_count = old_fields_set_count;
                    if let Some((replaced, ..)) = best {
                        crate::stack::drop_deep(replaced);
                    }
                    crate::stack::drop_lines(errors);
                    return Ok(success);
                }
                (exactness, fields_set_count) => {
                    let exactness = exactness.unwrap_or(Exactness::Lax);
                    let is_best =
                        best.as_ref().is_none_or(|(_, best_exactness, best_count)| {
                            match (*best_count, fields_set_count) {
                                (Some(current), Some(new)) if current != new => current < new,
                                _ => *best_exactness < exactness,
                            }
                        });
                    // A choice that is not kept is released without recursion.
                    if is_best {
                        if let Some((replaced, ..)) =
                            best.replace((success, exactness, fields_set_count))
                        {
                            crate::stack::drop_deep(replaced);
                        }
                    } else {
                        crate::stack::drop_deep(success);
                    }
                }
            },
            Err(ValError::Lines(lines)) => {
                if best.is_none() {
                    let label = LocItem::Str(choice.name());
                    errors.extend(lines.into_iter().map(|line| line.with_outer(label.clone())));
                } else {
                    crate::stack::drop_lines(lines);
                }
            }
            Err(raised) => {
                state.exactness = old_exactness;
                state.fields_set_count = old_fields_set_count;
                if let Some((replaced, ..)) = best {
                    crate::stack::drop_deep(replaced);
                }
                crate::stack::drop_lines(errors);
                return Err(raised);
            }
        }
    }
    state.exactness = old_exactness;
    state.fields_set_count = old_fields_set_count;
    if let Some((success, exactness, fields_set_count)) = best {
        crate::stack::drop_lines(errors);
        state.floor_exactness(exactness);
        if let Some(count) = fields_set_count {
            // `add_fields_set`.
            *state.fields_set_count.get_or_insert(0) += count;
        }
        return Ok(success);
    }
    match custom_error {
        Some((type_name, message)) => {
            crate::stack::drop_lines(errors);
            Err(ValError::new(
                ErrorKind::custom(type_name, message),
                input.to_value(),
            ))
        }
        None => Err(ValError::Lines(errors)),
    }
}

/// `validate_model_fields` with `from_attributes`: the mapping a tagged union reads its tag
/// from, or the object whose attributes it reads.
fn tag_of(discriminator: &[String], input: Input<'_>) -> ValResult<Option<Value>> {
    let first = |get: &dyn Fn(&str) -> Option<Value>| discriminator.iter().find_map(|key| get(key));
    match input {
        Input::Py(Value::Dict(dict)) => Ok(first(&|key| dict.get_str(key).cloned())),
        Input::Py(Value::Model(model)) => Ok(first(&|key| model.get(key).cloned())),
        // An object whose class is not of `builtins`, `datetime` or `collections`
        // (`from_attributes_applicable`): its attributes, which the port does not read.
        Input::Py(Value::Ext(_) | Value::Enum(_)) => Ok(None),
        // `(obj, kwargs)`: the kwargs first, then the attributes of `obj`.
        Input::Py(Value::Tuple(items))
            if items.len() == 2
                && matches!(items[1], Value::Dict(_))
                && matches!(items[0], Value::Model(_) | Value::Ext(_) | Value::Enum(_)) =>
        {
            let (Value::Dict(kwargs), object) = (&items[1], &items[0]) else {
                return Ok(None);
            };
            Ok(first(&|key| match (kwargs.get_str(key), object) {
                (Some(tag), _) => Some(tag.clone()),
                (None, Value::Model(model)) => model.get(key).cloned(),
                (None, _) => None,
            }))
        }
        Input::Py(_) => Err(error("model_attributes_type", input)),
        Input::Json(JsonValue::Object(pairs)) => Ok(first(&|key| {
            pairs
                .iter()
                .rev()
                .find(|(name, _)| name == key)
                .map(|(_, value)| json_to_value(value))
        })),
        Input::Json(_) | Input::Key(_) => Err(error("dict_type", input)),
    }
}

fn validate_tagged(
    discriminator: &[String],
    choices: &[(Value, CoreSchema)],
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    // `LookupKey`'s `Display`: the keys as reprs, joined by " | ".
    let discriminator_repr = discriminator
        .iter()
        .map(|key| Value::Str(key.clone()).repr())
        .collect::<Vec<_>>()
        .join(" | ");
    let Some(tag) = tag_of(discriminator, input)? else {
        return Err(ValError::new(
            ErrorKind::new(
                "union_tag_not_found",
                vec![("discriminator", Value::Str(discriminator_repr))],
            ),
            input.to_value(),
        ));
    };
    let tags: Vec<Value> = choices.iter().map(|(tag, _)| tag.clone()).collect();
    // `find_call_validator`: a lookup that fails (an int beyond `i64`) finds no choice, and
    // the location of an error in the choice is the tag of the input (`1.0`, not `1`).
    if let Ok(Some(found)) = literal_lookup(&tags, Input::Py(&tag))
        && let Some((_, schema)) = choices.iter().find(|(t, _)| py_eq(t, &found))
    {
        return validate(schema, input, state)
            .map_err(|e| e.with_outer(&LocItem::from_value(&tag)));
    }
    let expected_tags = tags.iter().map(Value::repr).collect::<Vec<_>>().join(", ");
    Err(ValError::new(
        ErrorKind::new(
            "union_tag_invalid",
            vec![
                ("discriminator", Value::Str(discriminator_repr)),
                ("tag", Value::Str(tag.str())),
                ("expected_tags", Value::Str(expected_tags)),
            ],
        ),
        input.to_value(),
    ))
}

// --------------------------------------------------------------------------------------
// Containers
// --------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum SequenceKind {
    List,
    Tuple,
    Set,
    FrozenSet,
}

/// An item of a sequence input.
#[derive(Clone, Copy)]
enum Item<'a> {
    Py(&'a Value),
    Json(&'a JsonValue),
}

impl<'a> Item<'a> {
    fn input(self) -> Input<'a> {
        match self {
            Self::Py(value) => Input::Py(value),
            Self::Json(json) => Input::Json(json),
        }
    }
}

/// `validate_list`, `validate_tuple` and `validate_set`: the items of a sequence input and
/// whether it was the exact type. In lax mode a model is an iterable that is not a mapping
/// (`extract_sequence_iterable`): `BaseModel.__iter__` yields the `(name, value)` pairs of
/// `__dict__` without a leading underscore, then those of the extra, kept in `pairs`; an
/// extension object yields its [`crate::value::ExtObject::sequence_items`], also kept in
/// `pairs`.
fn sequence<'a>(
    input: Input<'a>,
    strict: bool,
    kind: SequenceKind,
    pairs: &'a mut Vec<Value>,
) -> ValResult<(Vec<Item<'a>>, bool)> {
    let type_error = match kind {
        SequenceKind::List => "list_type",
        SequenceKind::Tuple => "tuple_type",
        SequenceKind::Set => "set_type",
        SequenceKind::FrozenSet => "frozen_set_type",
    };
    match input {
        Input::Json(JsonValue::Array(items)) => Ok((items.iter().map(Item::Json).collect(), true)),
        Input::Json(_) | Input::Key(_) => Err(error(type_error, input)),
        Input::Py(value) => {
            let (items, exact) = match (value, kind) {
                (Value::List(items), SequenceKind::List)
                | (Value::Tuple(items), SequenceKind::Tuple)
                | (Value::Set(items), SequenceKind::Set)
                | (Value::FrozenSet(items), SequenceKind::FrozenSet) => (items, true),
                (
                    Value::List(items)
                    | Value::Tuple(items)
                    | Value::Set(items)
                    | Value::FrozenSet(items),
                    _,
                ) if !strict => (items, false),
                (Value::Model(model), _) if !strict => {
                    pairs.extend(
                        model
                            .dict
                            .iter()
                            .filter(|(key, _)| !key.starts_with('_'))
                            .chain(model.extra.iter().flatten())
                            .map(|(key, value)| {
                                Value::Tuple(vec![Value::Str(key.clone()), value.clone()])
                            }),
                    );
                    (&*pairs, false)
                }
                (Value::Ext(ext), _) if !strict => match ext.0.sequence_items() {
                    Some(items) => {
                        pairs.extend(items);
                        (&*pairs, false)
                    }
                    None => return Err(error(type_error, input)),
                },
                _ => return Err(error(type_error, input)),
            };
            Ok((items.iter().map(Item::Py).collect(), exact))
        }
    }
}

/// The length pydantic-core reports in `too_long`: `None` for an input it iterates without a
/// length (`generic_len` of a model or an extension object is `None`, whether the object
/// has a `__len__` or not).
fn known_length(input: Input<'_>, length: usize) -> Option<usize> {
    match input {
        Input::Py(Value::Model(_) | Value::Ext(_)) => None,
        _ => Some(length),
    }
}

/// `too_long` of a container; `actual_length` is `None` where pydantic-core does not know it
/// (a set or a dict, which count their items after deduplication).
fn too_long(
    field_type: &str,
    max_length: usize,
    actual_length: Option<usize>,
    input: Input<'_>,
) -> ValError {
    ValError::new(
        ErrorKind::new(
            "too_long",
            vec![
                ("field_type", Value::Str(field_type.to_owned())),
                ("max_length", count_value(max_length)),
                (
                    "actual_length",
                    actual_length.map_or(Value::None, count_value),
                ),
            ],
        ),
        input.to_value(),
    )
}

/// `validate_iter_to_vec` with its `MaxLengthCheck`: every item counts, valid or not, and a
/// list too long fails with that error alone.
fn validate_list_items(
    items: &[Item<'_>],
    schema: &CoreSchema,
    max_length: Option<usize>,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Vec<Value>> {
    let mut output = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let result = match validate(schema, item.input(), state) {
            Err(raised @ ValError::Raised(_)) => return Err(raised),
            result => result,
        };
        if let Some(max_length) = max_length
            && index + 1 > max_length
        {
            return Err(too_long(
                "List",
                max_length,
                known_length(input, items.len()),
                input,
            ));
        }
        match result {
            Ok(value) => output.push(value),
            Err(error) => {
                if let ValError::Lines(lines) = error {
                    errors.extend(
                        lines
                            .into_iter()
                            .map(|line| line.with_outer(LocItem::from(index))),
                    );
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(output)
    } else {
        Err(ValError::Lines(errors))
    }
}

/// `validate_iter_to_set`: the length of the set is checked after every valid item;
/// `field_type` names a set or a frozenset in `too_long`.
fn validate_set_items(
    items: &[Item<'_>],
    schema: &CoreSchema,
    max_length: Option<usize>,
    field_type: &str,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Vec<Value>> {
    let mut output = crate::value::TrySet::default();
    let mut errors = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match validate(schema, item.input(), state) {
            // `validate_add`: a `TypeError` of `set.add` (an item without a hash, or one its
            // comparison raises) is `set_item_not_hashable`, another exception propagates.
            Ok(value) => match output.add(value) {
                Ok(()) => {
                    if let Some(max_length) = max_length
                        && output.len() > max_length
                    {
                        return Err(too_long(field_type, max_length, None, input));
                    }
                }
                Err(error) if error.class == "TypeError" => errors.push(
                    LineError::new(
                        ErrorKind::simple("set_item_not_hashable"),
                        item.input().to_value(),
                    )
                    .with_outer(LocItem::from(index)),
                ),
                Err(error) => return Err(ValError::Raised(error)),
            },
            Err(ValError::Lines(lines)) => {
                errors.extend(
                    lines
                        .into_iter()
                        .map(|line| line.with_outer(LocItem::from(index))),
                );
            }
            Err(raised) => return Err(raised),
        }
    }
    if errors.is_empty() {
        Ok(output.into_items())
    } else {
        Err(ValError::Lines(errors))
    }
}

fn count_value(count: usize) -> Value {
    Value::Int(Int::Small(i64::try_from(count).unwrap_or(i64::MAX)))
}

/// `min_length_check`: after a validation without errors.
fn check_min_length(
    length: usize,
    min_length: Option<usize>,
    field_type: &str,
    input: Input<'_>,
) -> ValResult<()> {
    if let Some(min_length) = min_length
        && length < min_length
    {
        return Err(ValError::new(
            ErrorKind::new(
                "too_short",
                vec![
                    ("field_type", Value::Str(field_type.to_owned())),
                    ("min_length", count_value(min_length)),
                    ("actual_length", count_value(length)),
                ],
            ),
            input.to_value(),
        ));
    }
    Ok(())
}

/// The iterator of pydantic-core's `NextCountingIterator`: every call of `next` counts,
/// also one that finds no item.
struct Counting<'a, 'b> {
    items: std::slice::Iter<'b, Item<'a>>,
    count: usize,
}

impl<'a> Counting<'a, '_> {
    fn next(&mut self) -> Option<(usize, Item<'a>)> {
        let count = self.count;
        self.count += 1;
        self.items.next().map(|item| (count, *item))
    }
}

/// The output and the errors of a tuple validation in progress (`validators/tuple.rs`).
struct TupleRun<'i> {
    input: Input<'i>,
    actual_length: Option<usize>,
    max_length: Option<usize>,
    output: Vec<Value>,
    errors: Vec<LineError>,
}

impl TupleRun<'_> {
    fn too_long(&self, max_length: usize) -> ValError {
        too_long("Tuple", max_length, self.actual_length, self.input)
    }

    /// `push_output_item`: the `max_length` of the schema is checked after every item.
    fn push(&mut self, item: Value) -> ValResult<()> {
        self.output.push(item);
        if let Some(max_length) = self.max_length
            && self.output.len() > max_length
        {
            return Err(self.too_long(max_length));
        }
        Ok(())
    }

    fn validated(&mut self, result: ValResult<Value>, index: usize) -> ValResult<()> {
        match result {
            Ok(item) => self.push(item),
            Err(ValError::Lines(lines)) => {
                self.errors.extend(
                    lines
                        .into_iter()
                        .map(|line| line.with_outer(LocItem::from(index))),
                );
                Ok(())
            }
            Err(raised) => Err(raised),
        }
    }

    /// `validate_tuple_items`: one item per validator, `missing` where the input ends.
    fn items(
        &mut self,
        validators: &[CoreSchema],
        items: &mut Counting<'_, '_>,
        state: &mut State,
    ) -> ValResult<()> {
        for validator in validators {
            match items.next() {
                Some((index, item)) => {
                    let result = validate(validator, item.input(), state);
                    self.validated(result, index)?;
                }
                None => {
                    let index = items.count - 1;
                    self.errors.push(
                        LineError::new(ErrorKind::simple("missing"), self.input.to_value())
                            .with_outer(LocItem::from(index)),
                    );
                }
            }
        }
        Ok(())
    }
}

/// `validators/tuple.rs:TupleValidator::validate` with `validate_tuple_variable`.
///
/// Ported as is: the items after a variadic item are validated with the index of the item
/// before them once the variadic item took at least one item (pydantic-core starts their
/// counter at the last index of the loop).
fn validate_tuple(
    validators: &[CoreSchema],
    variadic: Option<usize>,
    lengths: Lengths,
    strict: bool,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let mut pairs = Vec::new();
    let (values, exact) = sequence(
        input,
        state.strict_or(strict),
        SequenceKind::Tuple,
        &mut pairs,
    )?;
    if !exact {
        state.floor_exactness(Exactness::Lax);
    }
    let mut run = TupleRun {
        input,
        actual_length: known_length(input, values.len()),
        max_length: lengths.max_length,
        output: Vec::with_capacity(values.len().min(validators.len().max(1))),
        errors: Vec::new(),
    };
    let mut items = Counting {
        items: values.iter(),
        count: 0,
    };
    match variadic {
        Some(position) => {
            let (head, rest) = validators.split_at(position);
            let Some((variable, tail)) = rest.split_first() else {
                return Err(error("tuple_type", input));
            };
            run.items(head, &mut items, state)?;
            if tail.is_empty() {
                while let Some((index, item)) = items.next() {
                    let result = validate(variable, item.input(), state);
                    run.validated(result, index)?;
                }
            } else {
                let mut buffer: std::collections::VecDeque<Item<'_>> =
                    items.items.by_ref().take(tail.len()).copied().collect();
                let mut index = items.count;
                while let Some((buffer_item_index, item)) = items.next() {
                    index = buffer_item_index;
                    let Some(buffered) = buffer.pop_front() else {
                        break;
                    };
                    buffer.push_back(item);
                    let result = validate(variable, buffered.input(), state);
                    run.validated(result, buffer_item_index)?;
                }
                let buffered: Vec<Item<'_>> = buffer.into_iter().collect();
                let mut tail_items = Counting {
                    items: buffered.iter(),
                    count: index,
                };
                run.items(tail, &mut tail_items, state)?;
            }
        }
        None => {
            run.items(validators, &mut items, state)?;
            if items.next().is_some() {
                return Err(run.too_long(validators.len()));
            }
        }
    }
    if let Some(min_length) = lengths.min_length
        && run.output.len() < min_length
    {
        let actual = run.output.len();
        run.errors.push(LineError::new(
            ErrorKind::new(
                "too_short",
                vec![
                    ("field_type", Value::Str("Tuple".into())),
                    ("min_length", count_value(min_length)),
                    ("actual_length", count_value(actual)),
                ],
            ),
            input.to_value(),
        ));
    }
    if run.errors.is_empty() {
        Ok(Value::Tuple(run.output))
    } else {
        Err(ValError::Lines(run.errors))
    }
}

fn validate_dict(
    key_schema: &CoreSchema,
    value_schema: &CoreSchema,
    lengths: Lengths,
    input: Input<'_>,
    state: &mut State,
) -> ValResult<Value> {
    let pairs: Vec<(Input<'_>, Input<'_>, Value)> = match input {
        Input::Py(Value::Dict(dict)) => dict
            .iter()
            .map(|(key, value)| (Input::Py(key), Input::Py(value), key.clone()))
            .collect(),
        Input::Json(JsonValue::Object(pairs)) => pairs
            .iter()
            .map(|(key, value)| (Input::Key(key), Input::Json(value), Value::Str(key.clone())))
            .collect(),
        _ => return Err(error("dict_type", input)),
    };
    let mut output = Dict::new();
    let mut errors = Vec::new();
    for (key_input, value_input, raw_key) in pairs {
        let loc = LocItem::from_value(&raw_key);
        let key = match validate(key_schema, key_input, state) {
            Ok(key) => Some(key),
            Err(ValError::Lines(lines)) => {
                for line in lines {
                    errors.push(
                        line.with_outer(LocItem::Str("[key]".into()))
                            .with_outer(loc.clone()),
                    );
                }
                None
            }
            Err(raised) => return Err(raised),
        };
        let value = match validate(value_schema, value_input, state) {
            Ok(value) => Some(value),
            Err(ValError::Lines(lines)) => {
                for line in lines {
                    errors.push(line.with_outer(loc.clone()));
                }
                None
            }
            Err(raised) => return Err(raised),
        };
        if let (Some(key), Some(value)) = (key, value) {
            output.insert(key, value);
            if let Some(max_length) = lengths.max_length
                && output.len() > max_length
            {
                return Err(too_long("Dictionary", max_length, None, input));
            }
        }
    }
    if !errors.is_empty() {
        return Err(ValError::Lines(errors));
    }
    check_min_length(output.len(), lengths.min_length, "Dictionary", input)?;
    Ok(Value::Dict(output))
}

/// Returns a `ValidationError` of the given line errors.
#[must_use]
pub fn validation_error(
    title: &str,
    input_type: crate::errors::InputType,
    errors: Vec<LineError>,
) -> ValidationError {
    ValidationError {
        title: title.to_owned(),
        input_type,
        errors,
    }
}
