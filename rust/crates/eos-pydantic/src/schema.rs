//! Declaring models: the Rust form of a pydantic class (`schema` values built by plain
//! functions), and the core schema pydantic 2.14.4 generates from it (`_generate_schema.py`,
//! `_known_annotated_metadata.py`).
//!
//! A Python class
//!
//! ```python
//! class IntBounds(BaseModel):
//!     ge: int = Field(default=0, ge=0)
//! ```
//!
//! is declared as
//!
//! ```
//! use eos_pydantic::schema::{Field, ModelBuilder, Type};
//! let int_bounds = ModelBuilder::new("IntBounds")
//!     .field("ge", Type::Int, Field::default(0).ge(0))
//!     .build();
//! ```

use std::fmt;
use std::sync::Arc;

use regex::Regex;

use crate::validate::{
    CoreSchema, FloatBounds, FnError, InPlaceFn, IntBounds, Lengths, StrConstraints, ValidatorFn,
    WrapFn, enum_value,
};
use crate::value::{EnumClass, Int, ModelInstance, PyErrorValue, Value};

/// An annotation: the type of a field as Python writes it.
#[derive(Clone)]
pub enum Type {
    /// `Any`.
    Any,
    /// `None`.
    None,
    /// `bool`.
    Bool,
    /// `StrictBool` (`Annotated[bool, Strict()]`).
    StrictBool,
    /// `int`.
    Int,
    /// `float`.
    Float,
    /// `str`.
    Str,
    /// `bytes`.
    Bytes,
    /// `Literal[...]`.
    Literal(Vec<Value>),
    /// An enum class.
    Enum(Arc<EnumClass>),
    /// `Optional[T]`.
    Optional(Box<Type>),
    /// `Union[A, B, ...]`, `None` among the members makes it nullable.
    Union(Vec<Type>),
    /// `list[T]`.
    List(Box<Type>),
    /// `tuple[A, B]`.
    Tuple(Vec<Type>),
    /// `tuple[T, ...]`.
    TupleOf(Box<Type>),
    /// `set[T]`.
    Set(Box<Type>),
    /// `dict[K, V]`.
    Dict(Box<Type>, Box<Type>),
    /// A model class.
    Model(Arc<ModelClass>),
    /// `Annotated[T, metadata...]`.
    Annotated(Box<Type>, Vec<Meta>),
    /// A type of another crate.
    Ext(Arc<dyn ExtType>),
}

impl Type {
    /// `Optional[t]`.
    #[must_use]
    pub fn optional(t: Self) -> Self {
        Self::Optional(Box::new(t))
    }

    /// `list[t]`.
    #[must_use]
    pub fn list(t: Self) -> Self {
        Self::List(Box::new(t))
    }

    /// `set[t]`.
    #[must_use]
    pub fn set(t: Self) -> Self {
        Self::Set(Box::new(t))
    }

    /// `tuple[t, ...]`.
    #[must_use]
    pub fn tuple_of(t: Self) -> Self {
        Self::TupleOf(Box::new(t))
    }

    /// `dict[k, v]`.
    #[must_use]
    pub fn dict(k: Self, v: Self) -> Self {
        Self::Dict(Box::new(k), Box::new(v))
    }

    /// `Annotated[t, *metadata]`.
    #[must_use]
    pub fn annotated(t: Self, metadata: Vec<Meta>) -> Self {
        Self::Annotated(Box::new(t), metadata)
    }

    /// Returns the annotation as Python writes it (`int`, `Optional[str]`, `list[Inner]`).
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Any => "Any".into(),
            Self::None => "None".into(),
            Self::Bool => "bool".into(),
            Self::StrictBool => "StrictBool".into(),
            Self::Int => "int".into(),
            Self::Float => "float".into(),
            Self::Str => "str".into(),
            Self::Bytes => "bytes".into(),
            Self::Literal(values) => format!(
                "Literal[{}]",
                values
                    .iter()
                    .map(Value::repr)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Enum(class) => class.name.clone(),
            Self::Optional(inner) => format!("Optional[{}]", inner.text()),
            Self::Union(members) => format!(
                "Union[{}]",
                members
                    .iter()
                    .map(Self::text)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::List(inner) => format!("list[{}]", inner.text()),
            Self::Tuple(items) => format!(
                "tuple[{}]",
                items.iter().map(Self::text).collect::<Vec<_>>().join(", ")
            ),
            Self::TupleOf(inner) => format!("tuple[{}, ...]", inner.text()),
            Self::Set(inner) => format!("set[{}]", inner.text()),
            Self::Dict(k, v) => format!("dict[{}, {}]", k.text(), v.text()),
            Self::Model(class) => class.name.clone(),
            Self::Annotated(inner, metadata) => format!(
                "Annotated[{}, {}]",
                inner.text(),
                metadata
                    .iter()
                    .map(Meta::text)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Ext(ext) => ext.name().to_owned(),
        }
    }
}

/// A type of another crate, as `__get_pydantic_core_schema__` adds one: its core schema
/// and how it dumps.
pub trait ExtType: Send + Sync {
    /// The annotation's name (`Path`).
    fn name(&self) -> &str;
    /// The core schema that validates the type.
    fn core_schema(&self) -> CoreSchema;
}

/// The metadata of `Annotated` and the constraints of `Field(...)`.
#[derive(Clone)]
pub enum Meta {
    /// `Strict(...)` / `strict=`.
    Strict(bool),
    /// `Gt(...)` / `gt=`.
    Gt(Value),
    /// `Ge(...)` / `ge=`.
    Ge(Value),
    /// `Lt(...)` / `lt=`.
    Lt(Value),
    /// `Le(...)` / `le=`.
    Le(Value),
    /// `MultipleOf(...)` / `multiple_of=`.
    MultipleOf(Value),
    /// `MinLen(...)` / `min_length=`.
    MinLen(usize),
    /// `MaxLen(...)` / `max_length=`.
    MaxLen(usize),
    /// The general metadata of pydantic (`pattern`, `strip_whitespace`, `allow_inf_nan` of
    /// `Field(...)` and of `StringConstraints`), applied together.
    General {
        /// `pattern`.
        pattern: Option<String>,
        /// `strip_whitespace`.
        strip_whitespace: Option<bool>,
        /// `allow_inf_nan`.
        allow_inf_nan: Option<bool>,
    },
    /// `BeforeValidator(func)`.
    Before(ValidatorFn, String),
    /// `AfterValidator(func)`.
    After(ValidatorFn, String),
    /// `WrapValidator(func)`.
    Wrap(WrapFn, String),
    /// `PlainValidator(func)`.
    Plain(ValidatorFn, String),
    /// `Field(discriminator=...)` (or `Discriminator`) in `Annotated`: the union it annotates
    /// becomes a tagged union, wherever the annotation stands (an item of a list, a value of
    /// a dict, inside an `Optional`).
    Discriminator(String),
}

impl Meta {
    /// `StringConstraints(...)`: expanded as pydantic's `__iter__` does.
    #[must_use]
    pub fn string_constraints(
        strict: Option<bool>,
        min_length: Option<usize>,
        max_length: Option<usize>,
        pattern: Option<&str>,
        strip_whitespace: Option<bool>,
    ) -> Vec<Self> {
        let mut metadata = Vec::new();
        if let Some(min_length) = min_length {
            metadata.push(Self::MinLen(min_length));
        }
        if let Some(max_length) = max_length {
            metadata.push(Self::MaxLen(max_length));
        }
        if let Some(strict) = strict {
            metadata.push(Self::Strict(strict));
        }
        if strip_whitespace.is_some() || pattern.is_some() {
            metadata.push(Self::General {
                pattern: pattern.map(str::to_owned),
                strip_whitespace,
                allow_inf_nan: None,
            });
        }
        metadata
    }

    /// `AfterValidator(func)`.
    pub fn after(
        name: &str,
        func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
    ) -> Self {
        Self::After(Arc::new(move |value, _| func(value)), name.to_owned())
    }

    /// Returns the metadata as Python's repr shows it.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Self::Strict(strict) => format!("Strict(strict={})", Value::Bool(*strict).repr()),
            Self::Gt(v) => format!("Gt(gt={})", v.repr()),
            Self::Ge(v) => format!("Ge(ge={})", v.repr()),
            Self::Lt(v) => format!("Lt(lt={})", v.repr()),
            Self::Le(v) => format!("Le(le={})", v.repr()),
            Self::MultipleOf(v) => format!("MultipleOf(multiple_of={})", v.repr()),
            Self::MinLen(n) => format!("MinLen(min_length={n})"),
            Self::MaxLen(n) => format!("MaxLen(max_length={n})"),
            Self::Discriminator(key) => {
                format!("discriminator={}", Value::from(key.as_str()).repr())
            }
            Self::General {
                pattern,
                strip_whitespace,
                allow_inf_nan,
            } => {
                let mut parts = Vec::new();
                if let Some(strip_whitespace) = strip_whitespace {
                    parts.push(format!(
                        "strip_whitespace={}",
                        Value::Bool(*strip_whitespace).repr()
                    ));
                }
                if let Some(pattern) = pattern {
                    parts.push(format!("pattern={}", Value::from(pattern.as_str()).repr()));
                }
                if let Some(allow_inf_nan) = allow_inf_nan {
                    parts.push(format!(
                        "allow_inf_nan={}",
                        Value::Bool(*allow_inf_nan).repr()
                    ));
                }
                format!("_PydanticGeneralMetadata({})", parts.join(", "))
            }
            Self::Before(_, name) => format!("BeforeValidator({name})"),
            Self::After(_, name) => format!("AfterValidator({name})"),
            Self::Wrap(_, name) => format!("WrapValidator({name})"),
            Self::Plain(_, name) => format!("PlainValidator({name})"),
        }
    }
}

/// The predicate of `Field(exclude_if=...)`.
pub type ExcludeIfFn = Arc<dyn Fn(&Value) -> Result<bool, PyErrorValue> + Send + Sync>;

/// The default of a field.
#[derive(Clone)]
pub enum Default {
    /// No default: the field is required.
    Required,
    /// `default=value`.
    Value(Value),
    /// `default_factory=func`, by its name.
    Factory(Arc<dyn Fn() -> Value + Send + Sync>, String),
}

impl fmt::Debug for Default {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Required => write!(f, "Required"),
            Self::Value(value) => write!(f, "Value({})", value.repr()),
            Self::Factory(_, name) => write!(f, "Factory({name})"),
        }
    }
}

/// `Field(...)`: the default, aliases, flags, constraints and metadata of a field.
#[derive(Clone)]
pub struct Field {
    /// The default.
    pub default: Default,
    /// `alias`: for validation and serialization.
    pub alias: Option<String>,
    /// `validation_alias`: one name or `AliasChoices`.
    pub validation_alias: Vec<String>,
    /// `serialization_alias`.
    pub serialization_alias: Option<String>,
    /// `exclude=True`.
    pub exclude: bool,
    /// `exclude_if`: the field is left out of a dump where this returns true for its value.
    pub exclude_if: Option<ExcludeIfFn>,
    /// `frozen=True`.
    pub frozen: bool,
    /// `validate_default`.
    pub validate_default: Option<bool>,
    /// `repr=False` turns this off.
    pub repr: bool,
    /// The constraints of `Field(...)` in the order pydantic collects them.
    pub metadata: Vec<Meta>,
    /// `discriminator`.
    pub discriminator: Option<String>,
    /// `title`.
    pub title: Option<String>,
    /// `description`.
    pub description: Option<String>,
    /// `examples`.
    pub examples: Option<Value>,
    /// `deprecated`.
    pub deprecated: Option<String>,
    /// `json_schema_extra` (a dict).
    pub json_schema_extra: Option<Value>,
    /// Pending general metadata (`pattern`, `allow_inf_nan`), added last.
    general: (Option<String>, Option<bool>),
}

impl Field {
    /// A required field (`Field()` or no default).
    #[must_use]
    pub fn required() -> Self {
        Self {
            default: Default::Required,
            alias: None,
            validation_alias: Vec::new(),
            serialization_alias: None,
            exclude: false,
            exclude_if: None,
            frozen: false,
            validate_default: None,
            repr: true,
            metadata: Vec::new(),
            discriminator: None,
            title: None,
            description: None,
            examples: None,
            deprecated: None,
            json_schema_extra: None,
            general: (None, None),
        }
    }

    /// `= value` or `Field(default=value)`.
    #[must_use]
    pub fn default(value: impl Into<Value>) -> Self {
        Self {
            default: Default::Value(value.into()),
            ..Self::required()
        }
    }

    /// `Field(default_factory=func)`.
    #[must_use]
    pub fn factory(name: &str, func: impl Fn() -> Value + Send + Sync + 'static) -> Self {
        Self {
            default: Default::Factory(Arc::new(func), name.to_owned()),
            ..Self::required()
        }
    }

    /// `alias=`.
    #[must_use]
    pub fn alias(mut self, alias: &str) -> Self {
        self.alias = Some(alias.to_owned());
        self
    }

    /// `validation_alias=` of one name, or `AliasChoices(...)` of several.
    #[must_use]
    pub fn validation_alias(mut self, choices: &[&str]) -> Self {
        self.validation_alias = choices.iter().map(|c| (*c).to_owned()).collect();
        self
    }

    /// `serialization_alias=`.
    #[must_use]
    pub fn serialization_alias(mut self, alias: &str) -> Self {
        self.serialization_alias = Some(alias.to_owned());
        self
    }

    /// `exclude=True`.
    #[must_use]
    pub fn exclude(mut self) -> Self {
        self.exclude = true;
        self
    }

    /// `exclude_if=predicate`: checked after the key filters and `exclude_none`, before
    /// `exclude_defaults` (`exclude_field_by_value`); what it raises propagates out of the dump.
    #[must_use]
    pub fn exclude_if(
        mut self,
        predicate: impl Fn(&Value) -> Result<bool, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
        self.exclude_if = Some(Arc::new(predicate));
        self
    }

    /// `frozen=True`.
    #[must_use]
    pub fn frozen(mut self) -> Self {
        self.frozen = true;
        self
    }

    /// `validate_default=`.
    #[must_use]
    pub fn validate_default(mut self, validate: bool) -> Self {
        self.validate_default = Some(validate);
        self
    }

    /// `repr=False`.
    #[must_use]
    pub fn no_repr(mut self) -> Self {
        self.repr = false;
        self
    }

    /// `strict=`.
    #[must_use]
    pub fn strict(mut self, strict: bool) -> Self {
        self.metadata.push(Meta::Strict(strict));
        self
    }

    /// `gt=`.
    #[must_use]
    pub fn gt(mut self, bound: impl Into<Value>) -> Self {
        self.metadata.push(Meta::Gt(bound.into()));
        self
    }

    /// `ge=`.
    #[must_use]
    pub fn ge(mut self, bound: impl Into<Value>) -> Self {
        self.metadata.push(Meta::Ge(bound.into()));
        self
    }

    /// `lt=`.
    #[must_use]
    pub fn lt(mut self, bound: impl Into<Value>) -> Self {
        self.metadata.push(Meta::Lt(bound.into()));
        self
    }

    /// `le=`.
    #[must_use]
    pub fn le(mut self, bound: impl Into<Value>) -> Self {
        self.metadata.push(Meta::Le(bound.into()));
        self
    }

    /// `multiple_of=`.
    #[must_use]
    pub fn multiple_of(mut self, bound: impl Into<Value>) -> Self {
        self.metadata.push(Meta::MultipleOf(bound.into()));
        self
    }

    /// `min_length=`.
    #[must_use]
    pub fn min_length(mut self, length: usize) -> Self {
        self.metadata.push(Meta::MinLen(length));
        self
    }

    /// `max_length=`.
    #[must_use]
    pub fn max_length(mut self, length: usize) -> Self {
        self.metadata.push(Meta::MaxLen(length));
        self
    }

    /// `pattern=`.
    #[must_use]
    pub fn pattern(mut self, pattern: &str) -> Self {
        self.general.0 = Some(pattern.to_owned());
        self
    }

    /// `allow_inf_nan=`.
    #[must_use]
    pub fn allow_inf_nan(mut self, allow: bool) -> Self {
        self.general.1 = Some(allow);
        self
    }

    /// `discriminator=`.
    #[must_use]
    pub fn discriminator(mut self, key: &str) -> Self {
        self.discriminator = Some(key.to_owned());
        self
    }

    /// `title=`.
    #[must_use]
    pub fn title(mut self, title: &str) -> Self {
        self.title = Some(title.to_owned());
        self
    }

    /// `description=`.
    #[must_use]
    pub fn description(mut self, description: &str) -> Self {
        self.description = Some(description.to_owned());
        self
    }

    /// `examples=`.
    #[must_use]
    pub fn examples(mut self, examples: Vec<Value>) -> Self {
        self.examples = Some(Value::List(examples));
        self
    }

    /// `deprecated=`.
    #[must_use]
    pub fn deprecated(mut self, message: &str) -> Self {
        self.deprecated = Some(message.to_owned());
        self
    }

    /// `json_schema_extra=`.
    #[must_use]
    pub fn json_schema_extra(mut self, extra: Value) -> Self {
        self.json_schema_extra = Some(extra);
        self
    }

    /// Returns the metadata in pydantic's order: the constraints, then the general metadata.
    #[must_use]
    pub fn all_metadata(&self) -> Vec<Meta> {
        let mut metadata = self.metadata.clone();
        if self.general.0.is_some() || self.general.1.is_some() {
            metadata.push(Meta::General {
                pattern: self.general.0.clone(),
                strip_whitespace: None,
                allow_inf_nan: self.general.1,
            });
        }
        metadata
    }
}

/// `extra=` of the model config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extra {
    /// `ignore` (the default).
    Ignore,
    /// `forbid`.
    Forbid,
    /// `allow`.
    Allow,
}

/// `model_config`.
#[derive(Debug, Clone)]
pub struct Config {
    /// `extra`.
    pub extra: Extra,
    /// `frozen`.
    pub frozen: bool,
    /// `validate_assignment`.
    pub validate_assignment: bool,
    /// `populate_by_name` (`validate_by_name`).
    pub populate_by_name: bool,
    /// `validate_default`.
    pub validate_default: bool,
    /// `use_enum_values`.
    pub use_enum_values: bool,
    /// `arbitrary_types_allowed`.
    pub arbitrary_types_allowed: bool,
    /// `allow_inf_nan`.
    pub allow_inf_nan: bool,
    /// `strict`.
    pub strict: bool,
    /// `ser_json_inf_nan`.
    pub ser_json_inf_nan: InfNan,
}

/// `ser_json_inf_nan`: how a dump to JSON writes a float that is not finite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InfNan {
    /// `null` (the default): `null` in JSON text, `None` for an inferred float in mode json.
    #[default]
    Null,
    /// `constants`: `Infinity`, `-Infinity` and `NaN` in JSON text.
    Constants,
    /// `strings`: `"Infinity"`, `"-Infinity"` and `"NaN"` in JSON text.
    Strings,
}

impl std::default::Default for Config {
    fn default() -> Self {
        Self {
            extra: Extra::Ignore,
            frozen: false,
            validate_assignment: false,
            populate_by_name: false,
            validate_default: false,
            use_enum_values: false,
            arbitrary_types_allowed: false,
            allow_inf_nan: true,
            strict: false,
            ser_json_inf_nan: InfNan::Null,
        }
    }
}

/// The function of a `@field_validator`, by mode.
#[derive(Clone)]
pub enum FieldValidatorFn {
    /// `mode="before"`.
    Before(ValidatorFn),
    /// `mode="after"`.
    After(ValidatorFn),
    /// `mode="wrap"`.
    Wrap(WrapFn),
    /// `mode="plain"`.
    Plain(ValidatorFn),
}

impl FieldValidatorFn {
    /// Returns the mode's name.
    #[must_use]
    pub fn mode(&self) -> &'static str {
        match self {
            Self::Before(_) => "before",
            Self::After(_) => "after",
            Self::Wrap(_) => "wrap",
            Self::Plain(_) => "plain",
        }
    }
}

/// A `@field_validator`: its fields (`*` for all), function and name.
#[derive(Clone)]
pub struct FieldValidator {
    /// The fields it validates.
    pub fields: Vec<String>,
    /// The function.
    pub func: FieldValidatorFn,
    /// The function's name.
    pub name: String,
}

/// The function of a `@model_validator`, by mode.
#[derive(Clone)]
pub enum ModelValidatorFn {
    /// `mode="before"`: receives the raw input.
    Before(ValidatorFn),
    /// `mode="after"`: receives the model instance and returns the result of validation.
    /// On assignment pydantic discards what it returns: use [`Self::AfterInPlace`] for a
    /// function that changes `self`.
    After(ValidatorFn),
    /// `mode="after"` for a function that changes `self` and returns it: the changes stay,
    /// on validation and on assignment, also when it raises afterwards.
    AfterInPlace(InPlaceFn),
    /// `mode="wrap"`: receives the raw input and the handler.
    Wrap(WrapFn),
}

/// A `@model_validator`.
#[derive(Clone)]
pub struct ModelValidator {
    /// The function.
    pub func: ModelValidatorFn,
    /// The function's name.
    pub name: String,
}

/// A function of a model instance (`@computed_field` and `@field_serializer`).
pub type InstanceFn = Arc<dyn Fn(&ModelInstance) -> Value + Send + Sync>;

/// A `@computed_field` property that can raise, as its Python function does.
pub type TryInstanceFn = Arc<dyn Fn(&ModelInstance) -> Result<Value, PyErrorValue> + Send + Sync>;

/// A `@computed_field`.
#[derive(Clone)]
pub struct ComputedField {
    /// The property's name.
    pub name: String,
    /// The return type.
    pub return_type: Type,
    /// The property: what it raises propagates out of `repr` and the dumps.
    pub func: TryInstanceFn,
    /// `description`: given, or the docstring of the property.
    pub description: Option<String>,
    /// `json_schema_extra` (a dict).
    pub json_schema_extra: Option<Value>,
    /// `repr` (true by default).
    pub repr: bool,
}

/// A `@field_serializer` in mode plain: returns the dumped value of a field.
pub type SerializerFn = Arc<dyn Fn(&ModelInstance, &Value) -> Value + Send + Sync>;

/// A `@field_serializer` in mode plain that can raise, as its Python function does.
pub type TrySerializerFn =
    Arc<dyn Fn(&ModelInstance, &Value) -> Result<Value, PyErrorValue> + Send + Sync>;

/// A `@field_serializer`.
#[derive(Clone)]
pub struct FieldSerializer {
    /// The fields it serializes.
    pub fields: Vec<String>,
    /// The function: what it raises propagates out of the dumps.
    pub func: TrySerializerFn,
    /// The function's name.
    pub name: String,
}

/// A field of a model class as declared, with the core schema pydantic builds for it.
#[derive(Clone)]
pub struct ModelField {
    /// The field name.
    pub name: String,
    /// The annotation.
    pub annotation: Type,
    /// `Field(...)`.
    pub field: Field,
    /// The keys validation looks up, in order of priority.
    pub lookup: Vec<String>,
    /// Whether the lookup holds aliases (a missing error then names the first).
    pub lookup_has_alias: bool,
    /// The core schema of the value (without the default).
    pub schema: CoreSchema,
    /// Whether the default is validated.
    pub validate_default: bool,
}

/// A model class: its name, config, fields and decorators.
pub struct ModelClass {
    /// The class name.
    pub name: String,
    /// `model_config`.
    pub config: Config,
    /// Whether the class is a `RootModel` (one field `root`).
    pub root: bool,
    /// The fields in declaration order.
    pub fields: Vec<ModelField>,
    /// The `@field_validator`s in definition order.
    pub field_validators: Vec<FieldValidator>,
    /// The `@model_validator`s in definition order.
    pub model_validators: Vec<ModelValidator>,
    /// The `@computed_field`s in definition order.
    pub computed: Vec<ComputedField>,
    /// The `@field_serializer`s.
    pub field_serializers: Vec<FieldSerializer>,
    /// The private attributes and their default factories.
    pub private: Vec<(String, Arc<dyn Fn() -> Value + Send + Sync>)>,
}

impl fmt::Debug for ModelClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModelClass({})", self.name)
    }
}

impl ModelClass {
    /// Returns the field of the given name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&ModelField> {
        self.fields.iter().find(|field| field.name == name)
    }
}

/// Builds a [`ModelClass`] in the order of the Python class body.
pub struct ModelBuilder {
    name: String,
    config: Config,
    root: bool,
    fields: Vec<(String, Type, Field)>,
    field_validators: Vec<FieldValidator>,
    model_validators: Vec<ModelValidator>,
    computed: Vec<ComputedField>,
    field_serializers: Vec<FieldSerializer>,
    private: Vec<(String, Arc<dyn Fn() -> Value + Send + Sync>)>,
}

impl ModelBuilder {
    /// `class <name>(BaseModel):`.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            config: Config::default(),
            root: false,
            fields: Vec::new(),
            field_validators: Vec::new(),
            model_validators: Vec::new(),
            computed: Vec::new(),
            field_serializers: Vec::new(),
            private: Vec::new(),
        }
    }

    /// `class <name>(RootModel[<root>]):`.
    #[must_use]
    pub fn root(name: &str, root: Type, field: Field) -> Self {
        let mut builder = Self::new(name);
        builder.root = true;
        builder.fields.push(("root".to_owned(), root, field));
        builder
    }

    /// `model_config = ConfigDict(...)`.
    #[must_use]
    pub fn config(mut self, config: Config) -> Self {
        self.config = config;
        self
    }

    /// `<name>: <annotation> = Field(...)`.
    #[must_use]
    pub fn field(mut self, name: &str, annotation: Type, field: Field) -> Self {
        self.fields.push((name.to_owned(), annotation, field));
        self
    }

    /// `@field_validator(*fields, mode=...)`.
    #[must_use]
    pub fn field_validator(mut self, fields: &[&str], name: &str, func: FieldValidatorFn) -> Self {
        self.field_validators.push(FieldValidator {
            fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            func,
            name: name.to_owned(),
        });
        self
    }

    /// `@model_validator(mode=...)`.
    #[must_use]
    pub fn model_validator(mut self, name: &str, func: ModelValidatorFn) -> Self {
        self.model_validators.push(ModelValidator {
            func,
            name: name.to_owned(),
        });
        self
    }

    /// `@computed_field` on a property.
    #[must_use]
    pub fn computed_field(
        self,
        name: &str,
        return_type: Type,
        description: Option<&str>,
        func: impl Fn(&ModelInstance) -> Value + Send + Sync + 'static,
    ) -> Self {
        self.try_computed_field(name, return_type, description, move |model| Ok(func(model)))
    }

    /// `@computed_field` on a property that can raise (`AttributeError` of a field that
    /// `model_construct` left out, a `TypeError` of its own).
    #[must_use]
    pub fn try_computed_field(
        mut self,
        name: &str,
        return_type: Type,
        description: Option<&str>,
        func: impl Fn(&ModelInstance) -> Result<Value, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
        self.computed.push(ComputedField {
            name: name.to_owned(),
            return_type,
            func: Arc::new(func),
            description: description.map(str::to_owned),
            json_schema_extra: None,
            repr: true,
        });
        self
    }

    /// `@computed_field(json_schema_extra=...)`: the `json_schema_extra` of the computed
    /// field declared last.
    #[must_use]
    pub fn computed_json_schema_extra(mut self, json_schema_extra: Value) -> Self {
        if let Some(computed) = self.computed.last_mut() {
            computed.json_schema_extra = Some(json_schema_extra);
        }
        self
    }

    /// `@field_serializer(*fields)` in mode plain.
    #[must_use]
    pub fn field_serializer(
        self,
        fields: &[&str],
        name: &str,
        func: impl Fn(&ModelInstance, &Value) -> Value + Send + Sync + 'static,
    ) -> Self {
        self.try_field_serializer(fields, name, move |model, value| Ok(func(model, value)))
    }

    /// `@field_serializer(*fields)` in mode plain with a function that can raise.
    #[must_use]
    pub fn try_field_serializer(
        mut self,
        fields: &[&str],
        name: &str,
        func: impl Fn(&ModelInstance, &Value) -> Result<Value, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
        self.field_serializers.push(FieldSerializer {
            fields: fields.iter().map(|f| (*f).to_owned()).collect(),
            func: Arc::new(func),
            name: name.to_owned(),
        });
        self
    }

    /// A private attribute `_<name>: ... = PrivateAttr(default_factory=...)`.
    #[must_use]
    pub fn private_attr(
        mut self,
        name: &str,
        factory: impl Fn() -> Value + Send + Sync + 'static,
    ) -> Self {
        self.private.push((name.to_owned(), Arc::new(factory)));
        self
    }

    /// Builds the class and the core schema of each field.
    ///
    /// # Panics
    ///
    /// On a declaration pydantic refuses at class creation: an invalid pattern, a constraint
    /// on a type that cannot take it, a discriminator on a type that is not a union of
    /// tagged choices, a validator of an unknown field. Each such panic is the error Python
    /// raises when the class is defined; validation, assignment, construction, copies, repr
    /// and dumps of a built class do not panic.
    #[must_use]
    pub fn build(self) -> Arc<ModelClass> {
        for validator in &self.field_validators {
            for name in &validator.fields {
                assert!(
                    name == "*" || self.fields.iter().any(|(n, _, _)| n == name),
                    "Decorators defined with incorrect fields: {}.{} (use check_fields=False if you're inheriting from the class and intend to add a field)",
                    self.name,
                    validator.name
                );
            }
        }
        let fields = self
            .fields
            .iter()
            .map(|(name, annotation, field)| {
                let mut schema = field_schema(annotation, field, &self.config);
                for validator in &self.field_validators {
                    if validator.fields.iter().any(|f| f == name || f == "*") {
                        schema = wrap_validator(schema, &validator.func, &validator.name);
                    }
                }
                let mut lookup = Vec::new();
                let aliases: Vec<String> = if field.validation_alias.is_empty() {
                    field.alias.iter().cloned().collect()
                } else {
                    field.validation_alias.clone()
                };
                let lookup_has_alias = !aliases.is_empty();
                lookup.extend(aliases);
                if !lookup_has_alias || self.config.populate_by_name {
                    lookup.push(name.clone());
                }
                ModelField {
                    name: name.clone(),
                    annotation: annotation.clone(),
                    field: field.clone(),
                    lookup,
                    lookup_has_alias,
                    schema,
                    validate_default: field
                        .validate_default
                        .unwrap_or(self.config.validate_default),
                }
            })
            .collect();
        Arc::new(ModelClass {
            name: self.name,
            config: self.config,
            root: self.root,
            fields,
            field_validators: self.field_validators,
            model_validators: self.model_validators,
            computed: self.computed,
            field_serializers: self.field_serializers,
            private: self.private,
        })
    }
}

fn wrap_validator(schema: CoreSchema, func: &FieldValidatorFn, name: &str) -> CoreSchema {
    let name = name.to_owned();
    match func {
        FieldValidatorFn::Before(func) => CoreSchema::Before {
            func: Arc::clone(func),
            name,
            inner: Box::new(schema),
        },
        FieldValidatorFn::After(func) => CoreSchema::After {
            func: Arc::clone(func),
            name,
            inner: Box::new(schema),
        },
        FieldValidatorFn::Wrap(func) => CoreSchema::Wrap {
            func: Arc::clone(func),
            name,
            inner: Box::new(schema),
        },
        FieldValidatorFn::Plain(func) => CoreSchema::Plain {
            func: Arc::clone(func),
            name,
        },
    }
}

/// The core schema of a field: the annotation's, then the metadata of `Field(...)` and the
/// discriminator.
fn field_schema(annotation: &Type, field: &Field, config: &Config) -> CoreSchema {
    let mut schema = type_schema(annotation, config);
    for meta in field.all_metadata() {
        schema = apply_meta(schema, &meta);
    }
    if let Some(discriminator) = &field.discriminator {
        schema = apply_discriminator(schema, discriminator);
    }
    schema
}

/// The core schema of an annotation (`generate_schema`).
pub(crate) fn type_schema(annotation: &Type, config: &Config) -> CoreSchema {
    let strict = config.strict;
    match annotation {
        Type::Any => CoreSchema::Any,
        Type::None => CoreSchema::None,
        Type::Bool => CoreSchema::Bool { strict },
        Type::StrictBool => CoreSchema::Bool { strict: true },
        Type::Int => CoreSchema::Int {
            strict,
            bounds: IntBounds::default(),
        },
        Type::Float => CoreSchema::Float {
            strict,
            allow_inf_nan: config.allow_inf_nan,
            bounds: FloatBounds::default(),
        },
        Type::Str => CoreSchema::Str {
            strict,
            constraints: StrConstraints::default(),
        },
        Type::Bytes => CoreSchema::Bytes { strict },
        Type::Literal(values) => CoreSchema::Literal(values.clone()),
        Type::Enum(class) => {
            let schema = CoreSchema::Enum {
                class: Arc::clone(class),
                strict,
            };
            if config.use_enum_values {
                CoreSchema::After {
                    func: Arc::new(|value, _| Ok(enum_value(value))),
                    name: "attrgetter".into(),
                    inner: Box::new(schema),
                }
            } else {
                schema
            }
        }
        Type::Optional(inner) => CoreSchema::Nullable(Box::new(type_schema(inner, config))),
        Type::Union(members) => {
            let nullable = members.iter().any(|m| matches!(m, Type::None));
            let mut choices: Vec<CoreSchema> = members
                .iter()
                .filter(|m| !matches!(m, Type::None))
                .map(|m| type_schema(m, config))
                .collect();
            let schema = if choices.len() == 1 {
                choices.remove(0)
            } else {
                CoreSchema::Union {
                    choices,
                    custom_error: None,
                    strict: false,
                }
            };
            if nullable {
                CoreSchema::Nullable(Box::new(schema))
            } else {
                schema
            }
        }
        Type::List(item) => CoreSchema::List {
            item: Box::new(type_schema(item, config)),
            lengths: Lengths::default(),
            strict,
        },
        Type::Tuple(items) => CoreSchema::Tuple {
            items: items.iter().map(|t| type_schema(t, config)).collect(),
            variadic: None,
            lengths: Lengths::default(),
            strict,
        },
        Type::TupleOf(item) => CoreSchema::Tuple {
            items: vec![type_schema(item, config)],
            variadic: Some(0),
            lengths: Lengths::default(),
            strict,
        },
        Type::Set(item) => CoreSchema::Set {
            item: Box::new(type_schema(item, config)),
            lengths: Lengths::default(),
            strict,
        },
        Type::Dict(key, value) => CoreSchema::Dict {
            key: Box::new(type_schema(key, config)),
            value: Box::new(type_schema(value, config)),
            lengths: Lengths::default(),
            strict,
        },
        Type::Model(class) => CoreSchema::Model(Arc::clone(class)),
        Type::Annotated(inner, metadata) => {
            let mut schema = type_schema(inner, config);
            for meta in metadata {
                schema = apply_meta(schema, meta);
            }
            schema
        }
        Type::Ext(ext) => ext.core_schema(),
    }
}

/// Returns an int of a constraint, converted as pydantic-core's int schema converts it
/// (`ge=0.0` becomes `0`).
fn constraint_int(bound: &Value) -> Int {
    match bound {
        Value::Int(int) => int.clone(),
        Value::Bool(b) => Int::Small(i64::from(*b)),
        Value::Float(float) if float.is_finite() && float.fract() == 0.0 => {
            crate::value::int_of_whole_float(*float)
        }
        other => panic!("int constraint {} is not an int", other.repr()),
    }
}

/// Returns a float of a constraint.
fn constraint_float(bound: &Value) -> f64 {
    match bound {
        Value::Float(float) => *float,
        Value::Int(int) => int.to_f64().unwrap_or(f64::INFINITY),
        Value::Bool(b) => f64::from(u8::from(*b)),
        other => panic!("float constraint {} is not a number", other.repr()),
    }
}

/// Applies one item of metadata to a schema (`_apply_single_annotation` and
/// `apply_known_metadata`).
#[allow(
    clippy::too_many_lines,
    reason = "one arm per constraint, as pydantic's table"
)]
fn apply_meta(schema: CoreSchema, meta: &Meta) -> CoreSchema {
    match meta {
        Meta::Discriminator(discriminator) => return apply_discriminator(schema, discriminator),
        Meta::Before(func, name) => {
            return CoreSchema::Before {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            };
        }
        Meta::After(func, name) => {
            return CoreSchema::After {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            };
        }
        Meta::Wrap(func, name) => {
            return CoreSchema::Wrap {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            };
        }
        Meta::Plain(func, name) => {
            return CoreSchema::Plain {
                func: Arc::clone(func),
                name: name.clone(),
            };
        }
        _ => {}
    }
    match schema {
        CoreSchema::Nullable(inner) => CoreSchema::Nullable(Box::new(apply_meta(*inner, meta))),
        CoreSchema::Before { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::Before {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)),
            }
        }
        CoreSchema::After { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::After {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)),
            }
        }
        CoreSchema::Wrap { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::Wrap {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)),
            }
        }
        CoreSchema::Int { strict, mut bounds } => {
            let strict = match meta {
                Meta::Strict(s) => *s,
                Meta::Gt(v) => {
                    bounds.gt = Some(constraint_int(v));
                    strict
                }
                Meta::Ge(v) => {
                    bounds.ge = Some(constraint_int(v));
                    strict
                }
                Meta::Lt(v) => {
                    bounds.lt = Some(constraint_int(v));
                    strict
                }
                Meta::Le(v) => {
                    bounds.le = Some(constraint_int(v));
                    strict
                }
                Meta::MultipleOf(v) => {
                    bounds.multiple_of = Some(constraint_int(v));
                    strict
                }
                other => return python_constraint(CoreSchema::Int { strict, bounds }, other),
            };
            CoreSchema::Int { strict, bounds }
        }
        CoreSchema::Float {
            strict,
            allow_inf_nan,
            mut bounds,
        } => {
            let mut allow = allow_inf_nan;
            let strict = match meta {
                Meta::Strict(s) => *s,
                Meta::Gt(v) => {
                    bounds.gt = Some(constraint_float(v));
                    strict
                }
                Meta::Ge(v) => {
                    bounds.ge = Some(constraint_float(v));
                    strict
                }
                Meta::Lt(v) => {
                    bounds.lt = Some(constraint_float(v));
                    strict
                }
                Meta::Le(v) => {
                    bounds.le = Some(constraint_float(v));
                    strict
                }
                Meta::MultipleOf(v) => {
                    bounds.multiple_of = Some(constraint_float(v));
                    strict
                }
                Meta::General {
                    pattern: None,
                    strip_whitespace: None,
                    allow_inf_nan: Some(a),
                } => {
                    allow = *a;
                    strict
                }
                other => {
                    return python_constraint(
                        CoreSchema::Float {
                            strict,
                            allow_inf_nan,
                            bounds,
                        },
                        other,
                    );
                }
            };
            CoreSchema::Float {
                strict,
                allow_inf_nan: allow,
                bounds,
            }
        }
        CoreSchema::Str {
            strict,
            mut constraints,
        } => {
            let strict = match meta {
                Meta::Strict(s) => *s,
                Meta::MinLen(n) => {
                    constraints.min_length = Some(*n);
                    strict
                }
                Meta::MaxLen(n) => {
                    constraints.max_length = Some(*n);
                    strict
                }
                Meta::General {
                    pattern,
                    strip_whitespace,
                    allow_inf_nan: None,
                } => {
                    if let Some(pattern) = pattern {
                        let regex = Regex::new(pattern)
                            .unwrap_or_else(|e| panic!("invalid pattern {pattern}: {e}"));
                        constraints.pattern = Some((pattern.clone(), regex));
                    }
                    if let Some(strip) = strip_whitespace {
                        constraints.strip_whitespace = *strip;
                    }
                    strict
                }
                other => {
                    return python_constraint(
                        CoreSchema::Str {
                            strict,
                            constraints,
                        },
                        other,
                    );
                }
            };
            CoreSchema::Str {
                strict,
                constraints,
            }
        }
        CoreSchema::List {
            item,
            mut lengths,
            strict,
        } => {
            let strict = length_meta(meta, &mut lengths, strict);
            CoreSchema::List {
                item,
                lengths,
                strict,
            }
        }
        CoreSchema::Tuple {
            items,
            variadic,
            mut lengths,
            strict,
        } => {
            let strict = length_meta(meta, &mut lengths, strict);
            CoreSchema::Tuple {
                items,
                variadic,
                lengths,
                strict,
            }
        }
        CoreSchema::Set {
            item,
            mut lengths,
            strict,
        } => {
            let strict = length_meta(meta, &mut lengths, strict);
            CoreSchema::Set {
                item,
                lengths,
                strict,
            }
        }
        CoreSchema::Dict {
            key,
            value,
            mut lengths,
            strict,
        } => {
            let strict = length_meta(meta, &mut lengths, strict);
            CoreSchema::Dict {
                key,
                value,
                lengths,
                strict,
            }
        }
        CoreSchema::Bool { strict } => match meta {
            Meta::Strict(s) => CoreSchema::Bool { strict: *s },
            other => python_constraint(CoreSchema::Bool { strict }, other),
        },
        CoreSchema::Bytes { strict } => match meta {
            Meta::Strict(s) => CoreSchema::Bytes { strict: *s },
            other => python_constraint(CoreSchema::Bytes { strict }, other),
        },
        CoreSchema::Enum { class, strict } => match meta {
            Meta::Strict(s) => CoreSchema::Enum { class, strict: *s },
            other => python_constraint(CoreSchema::Enum { class, strict }, other),
        },
        CoreSchema::LaxOrStrict {
            lax,
            strict_schema,
            strict,
        } => match meta {
            Meta::Strict(s) => CoreSchema::LaxOrStrict {
                lax,
                strict_schema,
                strict: *s,
            },
            other => python_constraint(
                CoreSchema::LaxOrStrict {
                    lax,
                    strict_schema,
                    strict,
                },
                other,
            ),
        },
        other => python_constraint(other, meta),
    }
}

/// `min_length`, `max_length` and `strict` of a container; returns the strictness.
fn length_meta(meta: &Meta, lengths: &mut Lengths, strict: bool) -> bool {
    match meta {
        Meta::Strict(s) => *s,
        Meta::MinLen(n) => {
            lengths.min_length = Some(*n);
            strict
        }
        Meta::MaxLen(n) => {
            lengths.max_length = Some(*n);
            strict
        }
        other => panic!(
            "Unable to apply constraint '{}' to a container schema",
            other.text()
        ),
    }
}

/// A constraint the schema cannot take: pydantic wraps the schema in an after validator of
/// `_validators.py` (or a chain with a str schema for `pattern` and `strip_whitespace`).
fn python_constraint(schema: CoreSchema, meta: &Meta) -> CoreSchema {
    use crate::value::{Unorderable, py_compare};
    let numeric = |name: &'static str,
                   type_name: &'static str,
                   key: &'static str,
                   bound: &Value,
                   holds: fn(std::cmp::Ordering) -> bool| {
        let bound = bound.clone();
        CoreSchema::After {
            func: Arc::new(move |value: &Value, _| match py_compare(value, &bound) {
                Ok(Some(ordering)) if holds(ordering) => Ok(value.clone()),
                Ok(_) => Err(FnError::Known(Box::new(crate::errors::ErrorKind::new(
                    type_name,
                    vec![(key, bound.clone())],
                )))),
                Err(Unorderable) => Err(FnError::Other(crate::value::PyErrorValue {
                    class: "TypeError".into(),
                    message: format!(
                        "Unable to apply constraint '{key}' to supplied value {}",
                        value.str()
                    ),
                })),
            }),
            name: name.into(),
            inner: Box::new(schema.clone()),
        }
    };
    match meta {
        Meta::Gt(v) => numeric("greater_than_validator", "greater_than", "gt", v, |o| {
            o.is_gt()
        }),
        Meta::Ge(v) => numeric(
            "greater_than_or_equal_validator",
            "greater_than_equal",
            "ge",
            v,
            |o| o.is_ge(),
        ),
        Meta::Lt(v) => numeric("less_than_validator", "less_than", "lt", v, |o| o.is_lt()),
        Meta::Le(v) => numeric(
            "less_than_or_equal_validator",
            "less_than_equal",
            "le",
            v,
            |o| o.is_le(),
        ),
        Meta::General {
            pattern,
            strip_whitespace,
            allow_inf_nan,
        } => {
            let mut steps = vec![schema];
            if let Some(false) = allow_inf_nan {
                return CoreSchema::After {
                    func: Arc::new(|value: &Value, _| match value {
                        Value::Float(f) if !f.is_finite() => Err(FnError::Known(Box::new(
                            crate::errors::ErrorKind::simple("finite_number"),
                        ))),
                        other => Ok(other.clone()),
                    }),
                    name: "forbid_inf_nan_check".into(),
                    inner: Box::new(steps.remove(0)),
                };
            }
            for (pattern, strip) in [(pattern.clone(), None), (None, *strip_whitespace)] {
                if pattern.is_none() && strip.is_none() {
                    continue;
                }
                steps.push(apply_meta(
                    CoreSchema::Str {
                        strict: false,
                        constraints: StrConstraints::default(),
                    },
                    &Meta::General {
                        pattern,
                        strip_whitespace: strip,
                        allow_inf_nan: None,
                    },
                ));
            }
            CoreSchema::Chain(steps)
        }
        other => panic!(
            "Unable to apply constraint '{}' to schema of type '{}'",
            other.text(),
            schema.name()
        ),
    }
}

/// Turns a union of models into a tagged union on `discriminator`
/// (`_discriminated_union.apply_discriminator`).
fn apply_discriminator(schema: CoreSchema, discriminator: &str) -> CoreSchema {
    match schema {
        CoreSchema::Nullable(inner) => {
            CoreSchema::Nullable(Box::new(apply_discriminator(*inner, discriminator)))
        }
        CoreSchema::Union { choices, .. } => {
            let mut tagged = Vec::new();
            for choice in choices {
                let CoreSchema::Model(class) = &choice else {
                    panic!(
                        "discriminated union member {} is not a model",
                        choice.name()
                    );
                };
                let Some(field) = class.field(discriminator) else {
                    panic!(
                        "Model {} needs a discriminator field for key '{discriminator}'",
                        class.name
                    );
                };
                let Type::Literal(tags) = &field.annotation else {
                    panic!(
                        "Model {} needs field '{discriminator}' to be of type `Literal`",
                        class.name
                    );
                };
                for tag in tags {
                    tagged.push((tag.clone(), choice.clone()));
                }
            }
            CoreSchema::Tagged {
                discriminator: discriminator.to_owned(),
                choices: tagged,
            }
        }
        other => {
            // A declaration error, raised by pydantic when the class is created.
            let kind = other.name();
            let mut message = format!(
                "The core schema type '{kind}' is not a valid discriminated union variant."
            );
            if matches!(other, CoreSchema::List { .. }) {
                message.push_str(
                    " If you are making use of a list of union types, make sure the discriminator \
                     is applied to the union type and not the list (e.g. \
                     `list[Annotated[<T> | <U>, Field(discriminator=...)]]`).",
                );
            }
            panic!("TypeError: {message}");
        }
    }
}
