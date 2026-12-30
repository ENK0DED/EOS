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
    CoreSchema, FloatBounds, FnError, Handler, InPlaceFn, IntBounds, Lengths, RefusedSchema,
    StrConstraints, ValidatorFn, WrapFn, enum_value,
};
use crate::value::{EnumClass, Int, ModelInstance, PyErrorValue, Value, py_eq};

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
    /// `frozenset[T]`.
    FrozenSet(Box<Type>),
    /// `dict[K, V]`.
    Dict(Box<Type>, Box<Type>),
    /// A model class.
    Model(Arc<ModelClass>),
    /// `Annotated[T, metadata...]`.
    Annotated(Box<Type>, Vec<Meta>),
    /// A type of another crate.
    Ext(Arc<dyn ExtType>),
    /// A type variable of a generic class that the class leaves open (`T` of
    /// `class Base(BaseModel, Generic[T])`).
    TypeVar(Arc<TypeVar>),
    /// A container written without parameters (`list`, `dict`, `set`, `frozenset`,
    /// `tuple`), holding its `[Any]` form (`tuple[Any, ...]` for `tuple`): it validates and
    /// dumps as that form and differs from it only in its text. Built by [`Type::bare_list`]
    /// and its siblings.
    Bare(Box<Type>),
}

/// `TypeVar(name, *constraints, bound=bound)` where a generic class leaves it open
/// (`_unsubstituted_typevar_schema`): validated as its bound, as the union of its
/// constraints, or as `Any`, and dumped by inference in each case.
#[derive(Clone)]
pub struct TypeVar {
    /// The name (`__name__`).
    pub name: String,
    /// `bound=`.
    pub bound: Option<Type>,
    /// The constraints.
    pub constraints: Vec<Type>,
}

impl TypeVar {
    /// `TypeVar(name)`: validated as `Any`.
    #[must_use]
    pub fn unbound(name: &str) -> Type {
        Type::TypeVar(Arc::new(Self {
            name: name.to_owned(),
            bound: None,
            constraints: Vec::new(),
        }))
    }

    /// `TypeVar(name, bound=bound)`: validated as `bound`.
    #[must_use]
    pub fn bound(name: &str, bound: Type) -> Type {
        Type::TypeVar(Arc::new(Self {
            name: name.to_owned(),
            bound: Some(bound),
            constraints: Vec::new(),
        }))
    }

    /// `TypeVar(name, *constraints)`: validated as `Union[*constraints]`.
    #[must_use]
    pub fn constrained(name: &str, constraints: Vec<Type>) -> Type {
        Type::TypeVar(Arc::new(Self {
            name: name.to_owned(),
            bound: None,
            constraints,
        }))
    }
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

    /// `frozenset[t]`.
    #[must_use]
    pub fn frozenset(t: Self) -> Self {
        Self::FrozenSet(Box::new(t))
    }

    /// `list` without parameters.
    #[must_use]
    pub fn bare_list() -> Self {
        Self::Bare(Box::new(Self::list(Self::Any)))
    }

    /// `dict` without parameters.
    #[must_use]
    pub fn bare_dict() -> Self {
        Self::Bare(Box::new(Self::dict(Self::Any, Self::Any)))
    }

    /// `set` without parameters.
    #[must_use]
    pub fn bare_set() -> Self {
        Self::Bare(Box::new(Self::set(Self::Any)))
    }

    /// `frozenset` without parameters.
    #[must_use]
    pub fn bare_frozenset() -> Self {
        Self::Bare(Box::new(Self::frozenset(Self::Any)))
    }

    /// `tuple` without parameters.
    #[must_use]
    pub fn bare_tuple() -> Self {
        Self::Bare(Box::new(Self::tuple_of(Self::Any)))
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
            Self::FrozenSet(inner) => format!("frozenset[{}]", inner.text()),
            Self::Dict(k, v) => format!("dict[{}, {}]", k.text(), v.text()),
            Self::Model(class) => class.name.clone(),
            Self::Annotated(inner, metadata) => format!(
                "Annotated[{}, {}]",
                inner.text(),
                metadata
                    .iter()
                    .flat_map(Meta::item_texts)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Ext(ext) => ext.name().to_owned(),
            Self::TypeVar(var) => var.name.clone(),
            Self::Bare(form) => match &**form {
                Self::List(_) => "list".into(),
                Self::Dict(..) => "dict".into(),
                Self::Set(_) => "set".into(),
                Self::FrozenSet(_) => "frozenset".into(),
                Self::TupleOf(_) => "tuple".into(),
                other => other.text(),
            },
        }
    }
}

/// A type of another crate, as `__get_pydantic_core_schema__` adds one: its core schema
/// and how it dumps.
pub trait ExtType: Send + Sync {
    /// The annotation's name (`Path`).
    fn name(&self) -> &str;
    /// `repr` of the class: `<class 'module.Name'>`; the default writes the name alone.
    fn class_repr(&self) -> String {
        format!("<class '{}'>", self.name())
    }
    /// The core schema that validates the type.
    fn core_schema(&self) -> CoreSchema;
    /// The serializer of the type (`serialization` of its core schema): `None`, the default,
    /// dumps a value in a slot of the type by inference.
    fn serializer(&self) -> Option<ExtSerializer> {
        None
    }
    /// What `__get_pydantic_json_schema__` returns for the type in `mode`, as a Python
    /// dict; `None`, the default, where the schema is generated from the core schema.
    fn json_schema(&self, mode: JsonSchemaMode) -> Option<Value> {
        let _ = mode;
        None
    }
    /// The core schema `__get_pydantic_core_schema__` returns, as the dict of
    /// `pydantic_core.core_schema` with each function written as its `__name__`; `None`, the
    /// default, where the type does not state it.
    fn core_schema_description(&self) -> Option<Value> {
        None
    }
}

/// The mode of a dump, as a serializer function receives it (`info.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerMode {
    /// `model_dump()`: Python objects.
    Python,
    /// `model_dump(mode="json")` and `model_dump_json()`.
    Json,
}

/// The mode of a JSON Schema (`mode=` of `model_json_schema`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonSchemaMode {
    /// `validation`.
    Validation,
    /// `serialization`.
    Serialization,
}

/// The function of a serializer, by value and dump mode: what is dumped in place of the
/// value, or the exception the function raises.
pub type ExtSerializerFn =
    Arc<dyn Fn(&Value, SerMode) -> Result<Value, PyErrorValue> + Send + Sync>;

/// A plain serializer function with `info_arg=True` (`plain_serializer_function_ser_schema`):
/// it receives every value that stands in a slot of the type, also `None` or a value of
/// another type that `model_construct` put there; what it returns is dumped by inference.
#[derive(Clone)]
pub struct ExtSerializer {
    /// The function's `__name__`, as "Error calling function `{name}`" shows it.
    pub name: String,
    /// The function.
    pub func: ExtSerializerFn,
}

impl ExtSerializer {
    /// A serializer named `name`.
    pub fn new(
        name: &str,
        func: impl Fn(&Value, SerMode) -> Result<Value, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
        Self {
            name: name.to_owned(),
            func: Arc::new(func),
        }
    }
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
    /// `Field(...)` inside `Annotated`: one `FieldInfo` object. Below the top level of a
    /// field pydantic applies its metadata (and `discriminator`) at its place, as if the
    /// items stood there; in the top-level `Annotated` of a field its attributes merge into
    /// the field's (see [`ModelBuilder::field`]).
    FieldInfo(FieldInfo),
    /// `StringConstraints(...)` inside `Annotated`: grouped metadata pydantic expands into
    /// [`StringConstraints::items`].
    StringConstraints(StringConstraints),
}

/// One `FieldInfo` object of `Field(...)` inside `Annotated`, shared by its clones: two
/// annotations that reuse one `Field(ge=1)` hold the same object ([`FieldInfo::is_same`]),
/// two equal `Field(ge=1)` calls ([`Meta::field_info`] twice) two objects, which compare
/// unequal as `FieldInfo` (no `__eq__`) does.
#[derive(Clone)]
pub struct FieldInfo(Arc<Field>);

impl FieldInfo {
    /// A new object of `Field(...)`.
    #[must_use]
    pub fn new(field: Field) -> Self {
        Self(Arc::new(field))
    }

    /// The attributes and constraints the object holds.
    #[must_use]
    pub fn field(&self) -> &Field {
        &self.0
    }

    /// `a is b` (also `a == b`): whether both are the same object.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// `FieldInfo.metadata` in pydantic's order of the keywords, then the
    /// `discriminator`: what pydantic applies below the top level of a field.
    #[must_use]
    pub fn items(&self) -> Vec<Meta> {
        let mut items = self.0.all_metadata();
        if let Some(key) = &self.0.discriminator {
            items.push(Meta::Discriminator(key.clone()));
        }
        items
    }

    /// `repr` of the object (`FieldInfo.__repr_args__`, `annotation=NoneType` inside
    /// `Annotated`): the attributes that are set in the order of `__slots__`, `metadata`
    /// last. An `exclude_if` function is left out (Python shows its address).
    #[must_use]
    pub fn repr(&self) -> String {
        let field = &*self.0;
        let text = |value: &str| Value::from(value).repr();
        let flag = |value: bool| Value::Bool(value).repr();
        let mut parts = vec![
            "annotation=NoneType".to_owned(),
            format!(
                "required={}",
                flag(matches!(field.default, Default::Required))
            ),
        ];
        match &field.default {
            Default::Required => {}
            Default::Value(value) => parts.push(format!("default={}", value.repr())),
            Default::Factory(_, name) => parts.push(format!("default_factory={name}")),
        }
        if let Some(alias) = &field.alias {
            parts.push(format!("alias={}", text(alias)));
        }
        if field.alias.is_some()
            || field.validation_alias_form.is_some()
            || field.serialization_alias.is_some()
        {
            parts.push("alias_priority=2".to_owned());
        }
        if let Some(form) = &field.validation_alias_form
            && !matches!(form, ValidationAlias::Name(name) if field.alias.as_ref() == Some(name))
        {
            parts.push(format!("validation_alias={}", form.repr()));
        }
        if let Some(alias) = &field.serialization_alias
            && field.alias.as_ref() != Some(alias)
        {
            parts.push(format!("serialization_alias={}", text(alias)));
        }
        if let Some(title) = &field.title {
            parts.push(format!("title={}", text(title)));
        }
        if let Some(description) = &field.description {
            parts.push(format!("description={}", text(description)));
        }
        if let Some(examples) = &field.examples {
            parts.push(format!("examples={}", examples.repr()));
        }
        if field.exclude {
            parts.push("exclude=True".to_owned());
        }
        if let Some(key) = &field.discriminator {
            parts.push(format!("discriminator={}", text(key)));
        }
        if let Some(deprecated) = &field.deprecated {
            parts.push(format!("deprecated={}", text(deprecated)));
        }
        if let Some(extra) = &field.json_schema_extra {
            parts.push(format!("json_schema_extra={}", extra.repr()));
        }
        if field.frozen {
            parts.push("frozen=True".to_owned());
        }
        if let Some(validate) = field.validate_default {
            parts.push(format!("validate_default={}", flag(validate)));
        }
        if !field.repr {
            parts.push("repr=False".to_owned());
        }
        let metadata = field.all_metadata();
        if !metadata.is_empty() {
            let texts: Vec<String> = metadata.iter().map(Meta::text).collect();
            parts.push(format!("metadata=[{}]", texts.join(", ")));
        }
        format!("FieldInfo({})", parts.join(", "))
    }
}

/// `StringConstraints(...)` of pydantic: the arguments the port takes.
#[derive(Debug, Clone, std::default::Default, PartialEq, Eq)]
pub struct StringConstraints {
    /// `strip_whitespace=`.
    pub strip_whitespace: Option<bool>,
    /// `strict=`.
    pub strict: Option<bool>,
    /// `min_length=`.
    pub min_length: Option<usize>,
    /// `max_length=`.
    pub max_length: Option<usize>,
    /// `pattern=`.
    pub pattern: Option<String>,
}

impl StringConstraints {
    /// The metadata pydantic's `__iter__` expands it into.
    #[must_use]
    pub fn items(&self) -> Vec<Meta> {
        Meta::string_constraints(
            self.strict,
            self.min_length,
            self.max_length,
            self.pattern.as_deref(),
            self.strip_whitespace,
        )
    }

    /// `repr` of the dataclass: every field in order, `None` where it is not given.
    #[must_use]
    pub fn repr(&self) -> String {
        let flag = |value: Option<bool>| value.map_or("None".to_owned(), |b| Value::Bool(b).repr());
        let count = |value: Option<usize>| value.map_or("None".to_owned(), |n| n.to_string());
        format!(
            "StringConstraints(strip_whitespace={}, to_upper=None, to_lower=None, strict={}, \
             min_length={}, max_length={}, pattern={}, ascii_only=None)",
            flag(self.strip_whitespace),
            flag(self.strict),
            count(self.min_length),
            count(self.max_length),
            self.pattern
                .as_deref()
                .map_or("None".to_owned(), |pattern| Value::from(pattern).repr()),
        )
    }
}

impl Meta {
    /// The metadata pydantic applies for this item: the items of a `FieldInfo` and of
    /// `StringConstraints`, else the item itself.
    #[must_use]
    pub fn expanded(&self) -> Vec<Self> {
        match self {
            Self::FieldInfo(info) => info.items().iter().flat_map(Self::expanded).collect(),
            Self::StringConstraints(constraints) => constraints.items(),
            other => vec![other.clone()],
        }
    }

    /// `Field(...)` inside `Annotated`: a new `FieldInfo` object of all its attributes (a
    /// clone of the returned item is the same object, a second call another one).
    #[must_use]
    pub fn field_info(field: &Field) -> Self {
        Self::FieldInfo(FieldInfo::new(field.clone()))
    }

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
                // `Field(allow_inf_nan=...)` is pydantic's `AllowInfNan`, the other parts
                // are `_PydanticGeneralMetadata`: the texts as in the repr of an `Annotated`.
                let mut texts = Vec::new();
                if !parts.is_empty() {
                    texts.push(format!("_PydanticGeneralMetadata({})", parts.join(", ")));
                }
                if let Some(allow_inf_nan) = allow_inf_nan {
                    texts.push(format!(
                        "AllowInfNan(allow_inf_nan={})",
                        Value::Bool(*allow_inf_nan).repr()
                    ));
                }
                texts.join(", ")
            }
            Self::Before(_, name) => format!("BeforeValidator({name})"),
            Self::After(_, name) => format!("AfterValidator({name})"),
            Self::Wrap(_, name) => format!("WrapValidator({name})"),
            Self::Plain(_, name) => format!("PlainValidator({name})"),
            Self::FieldInfo(info) => info.repr(),
            Self::StringConstraints(constraints) => constraints.repr(),
        }
    }

    /// The texts of the recorder for the item (`_meta_texts`): those of the items a
    /// `FieldInfo` or `StringConstraints` holds, else [`Meta::text`].
    #[must_use]
    pub fn item_texts(&self) -> Vec<String> {
        self.expanded().iter().map(Self::text).collect()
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
    Factory(FactoryFn, String),
}

/// A default factory: the value, or the exception the function raises (the `OSError` of a
/// random source without entropy).
pub type FactoryFn = Arc<dyn Fn() -> Result<Value, PyErrorValue> + Send + Sync>;

impl fmt::Debug for Default {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Required => write!(f, "Required"),
            Self::Value(value) => write!(f, "Value({})", value.repr()),
            Self::Factory(_, name) => write!(f, "Factory({name})"),
        }
    }
}

/// An item of an `AliasPath` after its first key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathItem {
    /// A str key: an item of a dict.
    Key(String),
    /// An int: an item of a list or tuple (negative from the end), or of a dict with int keys
    /// (Python input only).
    Index(i64),
}

/// `AliasPath(first, *rest)`: the value at `first` of the input, then at each item of `rest`
/// of the value found so far (`LookupPath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasPath {
    /// The first key, a str.
    pub first: String,
    /// The items after it.
    pub rest: Vec<PathItem>,
}

impl AliasPath {
    /// `AliasPath(first, *rest)`.
    #[must_use]
    pub fn new(first: &str, rest: Vec<PathItem>) -> Self {
        Self {
            first: first.to_owned(),
            rest,
        }
    }

    /// A path of one key: how pydantic-core looks up a name.
    #[must_use]
    pub fn key(name: &str) -> Self {
        Self::new(name, Vec::new())
    }

    /// The list `AliasPath.convert_to_aliases` returns, as Python writes it (`['a', 1]`).
    #[must_use]
    pub fn list_repr(&self) -> String {
        let items = std::iter::once(Value::from(self.first.as_str()).repr())
            .chain(self.rest.iter().map(|item| match item {
                PathItem::Key(key) => Value::from(key.as_str()).repr(),
                PathItem::Index(index) => index.to_string(),
            }))
            .collect::<Vec<_>>();
        format!("[{}]", items.join(", "))
    }

    /// `repr(AliasPath(...))`: `AliasPath(path=['a', 1])`.
    #[must_use]
    pub fn repr(&self) -> String {
        format!("AliasPath(path={})", self.list_repr())
    }
}

/// A choice of `AliasChoices`: a name or a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasChoice {
    /// A str.
    Name(String),
    /// An `AliasPath`.
    Path(AliasPath),
}

impl AliasChoice {
    /// The choice as a lookup path.
    #[must_use]
    pub fn path(&self) -> AliasPath {
        match self {
            Self::Name(name) => AliasPath::key(name),
            Self::Path(path) => path.clone(),
        }
    }

    fn repr(&self) -> String {
        match self {
            Self::Name(name) => Value::from(name.as_str()).repr(),
            Self::Path(path) => path.repr(),
        }
    }
}

/// The most items of an `AliasPath` a model declares; a longer one is
/// [`crate::errors::not_ported`].
pub const MAX_ALIAS_PATH_ITEMS: usize = 1_000;

/// `FieldInfo.validation_alias` as written: a str, an `AliasPath` or `AliasChoices`, which
/// validate alike where they hold the same names but are different declarations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationAlias {
    /// `validation_alias="name"`, also what `Field(alias="name")` sets.
    Name(String),
    /// `validation_alias=AliasPath(...)`.
    Path(AliasPath),
    /// `validation_alias=AliasChoices(...)`.
    Choices(Vec<AliasChoice>),
}

impl ValidationAlias {
    /// The lookup paths in order of priority (`ValidationAlias::into_paths`).
    #[must_use]
    pub fn paths(&self) -> Vec<AliasPath> {
        match self {
            Self::Name(name) => vec![AliasPath::key(name)],
            Self::Path(path) => vec![path.clone()],
            Self::Choices(choices) => choices.iter().map(AliasChoice::path).collect(),
        }
    }

    /// `repr` of the Python value: `'name'`, `AliasPath(path=[...])` or
    /// `AliasChoices(choices=[...])`.
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            Self::Name(name) => Value::from(name.as_str()).repr(),
            Self::Path(path) => path.repr(),
            Self::Choices(choices) => format!(
                "AliasChoices(choices=[{}])",
                choices
                    .iter()
                    .map(AliasChoice::repr)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// The choices in order: those of `AliasChoices`, else the alias itself.
    #[must_use]
    pub fn choices(&self) -> Vec<AliasChoice> {
        match self {
            Self::Name(name) => vec![AliasChoice::Name(name.clone())],
            Self::Path(path) => vec![AliasChoice::Path(path.clone())],
            Self::Choices(choices) => choices.clone(),
        }
    }

    /// The first key of each path: what [`Field::validation_alias`] holds.
    fn first_keys(&self) -> Vec<String> {
        self.paths().into_iter().map(|path| path.first).collect()
    }
}

/// `Field(...)`: the default, aliases, flags, constraints and metadata of a field.
#[derive(Clone)]
pub struct Field {
    /// The default.
    pub default: Default,
    /// `alias`: for validation and serialization.
    pub alias: Option<String>,
    /// `validation_alias`: the first key of each of its paths, in order (the names of an
    /// `AliasChoices`); the declaration itself is [`Field::validation_alias_form`].
    pub validation_alias: Vec<String>,
    /// `validation_alias` as declared, `None` where only `alias` (or nothing) is given; see
    /// [`Field::effective_validation_alias`].
    pub validation_alias_form: Option<ValidationAlias>,
    /// `serialization_alias`.
    pub serialization_alias: Option<String>,
    /// `exclude=True`.
    pub exclude: bool,
    /// `exclude_if`: the field is left out of a dump where this returns true for its value.
    pub exclude_if: Option<ExcludeIfFn>,
    /// Omit a native extension's default in full dumps, preserving explicit PATCH values.
    pub omit_default: bool,
    /// Keep the default in dumps without defaults: it names the member of a tagged union, and
    /// without it nobody can read the dump again.
    pub keep_default: bool,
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
            validation_alias_form: None,
            serialization_alias: None,
            exclude: false,
            exclude_if: None,
            omit_default: false,
            keep_default: false,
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
        Self::try_factory(name, move || Ok(func()))
    }

    /// `Field(default_factory=func)` for a function that can raise: validation, construction
    /// and `exclude_defaults` raise its exception.
    #[must_use]
    pub fn try_factory(
        name: &str,
        func: impl Fn() -> Result<Value, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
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

    /// `validation_alias=AliasChoices(*choices)` of names.
    #[must_use]
    pub fn validation_alias(self, choices: &[&str]) -> Self {
        self.validation_alias_form(ValidationAlias::Choices(
            choices
                .iter()
                .map(|c| AliasChoice::Name((*c).to_owned()))
                .collect(),
        ))
    }

    /// `validation_alias="name"`, a str.
    #[must_use]
    pub fn validation_alias_name(self, name: &str) -> Self {
        self.validation_alias_form(ValidationAlias::Name(name.to_owned()))
    }

    /// `validation_alias=` as written: a str, an `AliasPath` or `AliasChoices`.
    #[must_use]
    pub fn validation_alias_form(mut self, alias: ValidationAlias) -> Self {
        self.validation_alias = alias.first_keys();
        self.validation_alias_form = Some(alias);
        self
    }

    /// `FieldInfo.validation_alias`: the declared one, else `alias` as a str
    /// (`Field(alias=...)` sets both).
    #[must_use]
    pub fn effective_validation_alias(&self) -> Option<ValidationAlias> {
        self.validation_alias_form
            .clone()
            .or_else(|| self.alias.clone().map(ValidationAlias::Name))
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

    /// Keep a default-valued extension out of full reference-compatible responses.
    /// Partial updates (`exclude_unset`) must still be able to restore the default.
    #[must_use]
    pub fn omit_default(mut self) -> Self {
        self.omit_default = true;
        self
    }

    /// Keep the default in dumps without defaults; see [`Field::keep_default`].
    #[must_use]
    pub fn keep_default(mut self) -> Self {
        self.keep_default = true;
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
        // `Field(gt=None)` sets no constraint.
        let bound = bound.into();
        if !matches!(bound, Value::None) {
            self.metadata.push(Meta::Gt(bound));
        }
        self
    }

    /// `ge=`.
    #[must_use]
    pub fn ge(mut self, bound: impl Into<Value>) -> Self {
        // `Field(ge=None)` sets no constraint.
        let bound = bound.into();
        if !matches!(bound, Value::None) {
            self.metadata.push(Meta::Ge(bound));
        }
        self
    }

    /// `lt=`.
    #[must_use]
    pub fn lt(mut self, bound: impl Into<Value>) -> Self {
        // `Field(lt=None)` sets no constraint.
        let bound = bound.into();
        if !matches!(bound, Value::None) {
            self.metadata.push(Meta::Lt(bound));
        }
        self
    }

    /// `le=`.
    #[must_use]
    pub fn le(mut self, bound: impl Into<Value>) -> Self {
        // `Field(le=None)` sets no constraint.
        let bound = bound.into();
        if !matches!(bound, Value::None) {
            self.metadata.push(Meta::Le(bound));
        }
        self
    }

    /// `multiple_of=`.
    #[must_use]
    pub fn multiple_of(mut self, bound: impl Into<Value>) -> Self {
        // `Field(multiple_of=None)` sets no constraint.
        let bound = bound.into();
        if !matches!(bound, Value::None) {
            self.metadata.push(Meta::MultipleOf(bound));
        }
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

    /// Returns `FieldInfo.metadata` as pydantic collects it (`_collect_metadata`): in the
    /// order of the keywords of `Field` (`strict`, `gt`, `ge`, `lt`, `le`, `multiple_of`,
    /// `min_length`, `max_length`, `allow_inf_nan`), whatever the order of the builder calls,
    /// then `_PydanticGeneralMetadata` of `pattern`.
    #[must_use]
    pub fn all_metadata(&self) -> Vec<Meta> {
        let rank = |meta: &Meta| match meta {
            Meta::Strict(_) => 0,
            Meta::Gt(_) => 1,
            Meta::Ge(_) => 2,
            Meta::Lt(_) => 3,
            Meta::Le(_) => 4,
            Meta::MultipleOf(_) => 5,
            Meta::MinLen(_) => 6,
            Meta::MaxLen(_) => 7,
            _ => 8,
        };
        let mut metadata = self.metadata.clone();
        metadata.sort_by_key(rank);
        if let Some(allow_inf_nan) = self.general.1 {
            metadata.push(Meta::General {
                pattern: None,
                strip_whitespace: None,
                allow_inf_nan: Some(allow_inf_nan),
            });
        }
        if let Some(pattern) = &self.general.0 {
            metadata.push(Meta::General {
                pattern: Some(pattern.clone()),
                strip_whitespace: None,
                allow_inf_nan: None,
            });
        }
        metadata
    }

    /// `FieldInfo._construct` of the field `annotation: Annotated[..., Field(a), ...] =
    /// self`: the attributes set of each `Field` inside the top-level `Annotated` in order,
    /// then of this one, each set attribute replacing the earlier (`alias` also sets the
    /// validation and serialization alias it implies, two `json_schema_extra` dicts merge).
    /// The metadata stays this field's; the annotation's follow it (see
    /// [`ModelField::metadata`]).
    ///
    /// # Errors
    ///
    /// `TypeError` "cannot specify both default and default_factory" where one `Field`
    /// sets a default and another a factory.
    fn merged(&self, annotation: &Type) -> Result<Self, PyErrorValue> {
        let infos = top_level_field_infos(annotation);
        if infos.is_empty() {
            return Ok(self.clone());
        }
        let mut merged = Self::required();
        let (mut has_default, mut has_factory) = (false, false);
        for layer in infos
            .iter()
            .map(FieldInfo::field)
            .chain(std::iter::once(self))
        {
            match &layer.default {
                Default::Required => {}
                Default::Value(_) => has_default = true,
                Default::Factory(..) => has_factory = true,
            }
            if !matches!(layer.default, Default::Required) {
                merged.default = layer.default.clone();
            }
            if layer.alias.is_some() {
                merged.alias.clone_from(&layer.alias);
                merged.validation_alias.clone_from(&layer.validation_alias);
                merged
                    .validation_alias_form
                    .clone_from(&layer.validation_alias_form);
                merged
                    .serialization_alias
                    .clone_from(&layer.serialization_alias);
            } else {
                if layer.validation_alias_form.is_some() {
                    merged.validation_alias.clone_from(&layer.validation_alias);
                    merged
                        .validation_alias_form
                        .clone_from(&layer.validation_alias_form);
                }
                if layer.serialization_alias.is_some() {
                    merged
                        .serialization_alias
                        .clone_from(&layer.serialization_alias);
                }
            }
            merged.exclude |= layer.exclude;
            if layer.exclude_if.is_some() {
                merged.exclude_if.clone_from(&layer.exclude_if);
            }
            merged.omit_default |= layer.omit_default;
            merged.keep_default |= layer.keep_default;
            merged.frozen |= layer.frozen;
            if layer.validate_default.is_some() {
                merged.validate_default = layer.validate_default;
            }
            merged.repr &= layer.repr;
            let replace = |into: &mut Option<String>, from: &Option<String>| {
                if from.is_some() {
                    into.clone_from(from);
                }
            };
            replace(&mut merged.discriminator, &layer.discriminator);
            replace(&mut merged.title, &layer.title);
            replace(&mut merged.description, &layer.description);
            replace(&mut merged.deprecated, &layer.deprecated);
            if layer.examples.is_some() {
                merged.examples.clone_from(&layer.examples);
            }
            merged.json_schema_extra =
                match (merged.json_schema_extra.take(), &layer.json_schema_extra) {
                    (Some(Value::Dict(earlier)), Some(Value::Dict(later))) => {
                        let mut union = earlier;
                        for (key, value) in later.iter() {
                            union.insert(key.clone(), value.clone());
                        }
                        Some(Value::Dict(union))
                    }
                    (_, Some(later)) => Some(later.clone()),
                    (earlier, None) => earlier,
                };
        }
        if has_default && has_factory {
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: "cannot specify both default and default_factory".into(),
            });
        }
        merged.metadata.clone_from(&self.metadata);
        merged.general.clone_from(&self.general);
        Ok(merged)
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
    /// `populate_by_name`: validation by name as well (see [`Config::validate_by`]). `true`
    /// is given as `True`; `false` is not given, unless [`Config::populate_by_name_given`].
    pub populate_by_name: bool,
    /// Whether `populate_by_name` is given, also as `False` (see
    /// [`Config::with_populate_by_name`]); `populate_by_name: true` is given without it.
    pub populate_by_name_given: bool,
    /// `validate_by_alias`, `None` where not given.
    pub validate_by_alias: Option<bool>,
    /// `validate_by_name`, `None` where not given.
    pub validate_by_name: Option<bool>,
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
    /// `revalidate_instances`.
    pub revalidate_instances: Revalidate,
}

/// `revalidate_instances`: what validation does with an instance of the model or of a
/// subclass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Revalidate {
    /// `never` (the default): the instance as it is, also of a subclass.
    #[default]
    Never,
    /// `always`: a new instance of the model from the fields of the instance.
    Always,
    /// `subclass-instances`: a new instance for an instance of a subclass.
    SubclassInstances,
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

impl Config {
    /// The config with `populate_by_name` given as `value`, `True` or `False`.
    #[must_use]
    pub fn with_populate_by_name(self, value: bool) -> Self {
        Self {
            populate_by_name: value,
            populate_by_name_given: true,
            ..self
        }
    }

    /// `(validate_by_alias, validate_by_name)` in effect (`_build_effective_config`): where
    /// `validate_by_name` is not given, a given `populate_by_name` sets `validate_by_alias`
    /// to `True` and `validate_by_name` to its own value, `True` or `False`; else
    /// `validate_by_alias=False` turns validation by name on.
    #[must_use]
    pub fn validate_by(&self) -> (bool, bool) {
        let by_alias = self.validate_by_alias.unwrap_or(true);
        match self.validate_by_name {
            Some(by_name) => (by_alias, by_name),
            None if self.populate_by_name || self.populate_by_name_given => {
                (true, self.populate_by_name)
            }
            None => (by_alias, !by_alias),
        }
    }
}

impl std::default::Default for Config {
    fn default() -> Self {
        Self {
            extra: Extra::Ignore,
            frozen: false,
            validate_assignment: false,
            populate_by_name: false,
            populate_by_name_given: false,
            validate_by_alias: None,
            validate_by_name: None,
            validate_default: false,
            use_enum_values: false,
            arbitrary_types_allowed: false,
            allow_inf_nan: true,
            strict: false,
            ser_json_inf_nan: InfNan::Null,
            revalidate_instances: Revalidate::Never,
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
    /// On assignment it receives what the inner validators returned; what it returns
    /// passes on to the validators around it and out of `model::validate_assignment`
    /// (`setattr` discards it). A result in the state of the target it received counts
    /// as `self`. Use [`Self::AfterInPlace`] for a function that changes `self`.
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
    /// `alias`: the key of a dump by alias (`include` and `exclude` name the property).
    pub alias: Option<String>,
    /// `title`.
    pub title: Option<String>,
    /// `description`: given, or the docstring of the property.
    pub description: Option<String>,
    /// `examples`.
    pub examples: Option<Value>,
    /// `deprecated`: the message, `"True"` for `deprecated=True`.
    pub deprecated: Option<String>,
    /// `json_schema_extra` (a dict).
    pub json_schema_extra: Option<Value>,
    /// `repr`: `repr` and `str` leave the field out where false. True by default, false
    /// for a private name (`_y`: `_wrapped_property_is_private`).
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
    /// The return annotation, `None` without one: the returned value is dumped by the
    /// serializer of this type (`return_schema`), else by inference (also for `Any`).
    pub return_type: Option<Type>,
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
    /// The paths of the validation alias in order of priority (`by_alias` of
    /// `LookupPathCollection`): validation looks them up, then the name, as the lookup type
    /// of the call allows.
    pub aliases: Vec<AliasPath>,
    /// The core schema of the value (without the default).
    pub schema: CoreSchema,
    /// Whether the default is validated.
    pub validate_default: bool,
}

impl ModelField {
    /// `FieldInfo.metadata` of the field: the metadata of its `Field(...)`, then that of its
    /// top-level `Annotated`, where a `Field(...)` stands as its metadata.
    #[must_use]
    pub fn metadata(&self) -> Vec<Meta> {
        field_metadata(&self.annotation, &self.field)
    }
}

/// A model class: its name, config, fields and decorators.
pub struct ModelClass {
    /// The class name.
    pub name: String,
    /// `__module__`, `None` where the declaration does not state it.
    pub module: Option<String>,
    /// `__qualname__` where it differs from the name (a class nested in another).
    pub qualname: Option<String>,
    /// `__doc__`: the docstring as Python 3.13 stores it (the indentation its lines share
    /// removed), `None` for a class without one.
    pub doc: Option<String>,
    /// The model classes this class derives from, for `isinstance`.
    pub bases: Vec<Arc<ModelClass>>,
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
    pub private: Vec<(String, FactoryFn)>,
    /// The generic class this class parametrizes (`Base` of `Base[Rec]`): `==` compares
    /// instances by it, and validation revalidates an instance of it.
    pub generic_origin: Option<Arc<ModelClass>>,
    /// The names annotated `ClassVar` in the class body (`__class_vars__` without those of
    /// the bases, see [`ModelClass::is_class_var`]).
    pub class_vars: Vec<String>,
}

impl fmt::Debug for ModelClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ModelClass({})", self.name)
    }
}

impl ModelClass {
    /// `issubclass(self, class)`: the class itself or one it derives from.
    #[must_use]
    pub fn inherits(&self, class: &Self) -> bool {
        std::ptr::eq(self, class) || self.bases.iter().any(|base| base.inherits(class))
    }

    /// `__qualname__`: the qualified name, the name unless it was declared.
    #[must_use]
    pub fn qualified_name(&self) -> &str {
        self.qualname.as_deref().unwrap_or(&self.name)
    }

    /// `repr(cls)`: `<class 'module.Qualname'>`; a class declared without a module is taken
    /// as one of the script that runs (`__main__`).
    #[must_use]
    pub fn repr(&self) -> String {
        format!(
            "<class '{}.{}'>",
            self.module.as_deref().unwrap_or("__main__"),
            self.qualified_name()
        )
    }

    /// `name in cls.__class_vars__`: a class variable of the class or of a class it
    /// derives from.
    #[must_use]
    pub fn is_class_var(&self, name: &str) -> bool {
        self.class_vars.iter().any(|class_var| class_var == name)
            || self.bases.iter().any(|base| base.is_class_var(name))
    }

    /// Returns the field of the given name.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&ModelField> {
        self.fields.iter().find(|field| field.name == name)
    }
}

/// Builds a [`ModelClass`] in the order of the Python class body.
pub struct ModelBuilder {
    name: String,
    bases: Vec<Arc<ModelClass>>,
    module: Option<String>,
    qualname: Option<String>,
    doc: Option<String>,
    config: Config,
    root: bool,
    fields: Vec<(String, Type, Field)>,
    field_validators: Vec<FieldValidator>,
    model_validators: Vec<ModelValidator>,
    computed: Vec<ComputedField>,
    field_serializers: Vec<FieldSerializer>,
    private: Vec<(String, FactoryFn)>,
    generic_origin: Option<Arc<ModelClass>>,
    class_vars: Vec<String>,
}

impl ModelBuilder {
    /// `class <name>(BaseModel):`.
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            bases: Vec::new(),
            module: None,
            qualname: None,
            doc: None,
            config: Config::default(),
            root: false,
            fields: Vec::new(),
            field_validators: Vec::new(),
            model_validators: Vec::new(),
            computed: Vec::new(),
            field_serializers: Vec::new(),
            private: Vec::new(),
            generic_origin: None,
            class_vars: Vec::new(),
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

    /// `class <name>(<base>):` for `isinstance`: an instance of this class passes where
    /// `base` is expected. The declaration states the fields, validators and config the
    /// class inherits itself. Private attribute factories and class variables are inherited.
    #[must_use]
    pub fn subclass_of(mut self, base: &Arc<ModelClass>) -> Self {
        self.bases.push(Arc::clone(base));
        self
    }

    /// `Base[Rec]`, the parametrized class of the generic class `origin`: a subclass of it
    /// (`isinstance`), equal to an instance of it with the same state, and revalidating an
    /// instance of it where this class is expected. Name it as pydantic does
    /// (`ModelBuilder::new("Base[Rec]")`) and declare its fields with the variables replaced.
    #[must_use]
    pub fn generic_of(mut self, origin: &Arc<ModelClass>) -> Self {
        self.bases.push(Arc::clone(origin));
        self.generic_origin = Some(Arc::clone(origin));
        self
    }

    /// `name: ClassVar[...] = ...` in the class body: no field, and `setattr` of the name on
    /// an instance raises `AttributeError` before any other check. A subclass has the class
    /// variables of its bases ([`ModelBuilder::subclass_of`]) without declaring them.
    #[must_use]
    pub fn class_var(mut self, name: &str) -> Self {
        self.class_vars.push(name.to_owned());
        self
    }

    /// The module the class statement stands in (`__module__`).
    #[must_use]
    pub fn module(mut self, module: &str) -> Self {
        self.module = Some(module.to_owned());
        self
    }

    /// `__qualname__`, for a class nested in another (`Outer.Inner`).
    #[must_use]
    pub fn qualname(mut self, qualname: &str) -> Self {
        self.qualname = Some(qualname.to_owned());
        self
    }

    /// The docstring of the class as Python 3.13 stores it (`__doc__`).
    #[must_use]
    pub fn doc(mut self, doc: &str) -> Self {
        self.doc = Some(doc.to_owned());
        self
    }

    /// `model_config = ConfigDict(...)`.
    #[must_use]
    pub fn config(mut self, config: Config) -> Self {
        self.config = config;
        self
    }

    /// `<name>: <annotation> = Field(...)` (`= value` is `Field::default(value)`). A
    /// `Field(...)` in the top-level `Annotated` of `annotation` ([`Meta::field_info`])
    /// merges into `field` as pydantic merges them: each attribute it sets (default, alias,
    /// description, ...) holds unless `field` or a later `Field` sets it too.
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
            alias: None,
            title: None,
            description: description.map(str::to_owned),
            examples: None,
            deprecated: None,
            json_schema_extra: None,
            repr: !name.starts_with('_'),
        });
        self
    }

    /// Changes the computed field declared last.
    fn last_computed(mut self, change: impl FnOnce(&mut ComputedField)) -> Self {
        if let Some(computed) = self.computed.last_mut() {
            change(computed);
        }
        self
    }

    /// `@computed_field(alias=...)`: the alias of the computed field declared last.
    #[must_use]
    pub fn computed_alias(self, alias: &str) -> Self {
        self.last_computed(|c| c.alias = Some(alias.to_owned()))
    }

    /// `@computed_field(title=...)`: the title of the computed field declared last.
    #[must_use]
    pub fn computed_title(self, title: &str) -> Self {
        self.last_computed(|c| c.title = Some(title.to_owned()))
    }

    /// `@computed_field(examples=[...])`: the examples of the computed field declared last.
    #[must_use]
    pub fn computed_examples(self, examples: Vec<Value>) -> Self {
        self.last_computed(|c| c.examples = Some(Value::List(examples)))
    }

    /// `@computed_field(deprecated=...)`: the message of the computed field declared last,
    /// `"True"` for `deprecated=True`.
    #[must_use]
    pub fn computed_deprecated(self, message: &str) -> Self {
        self.last_computed(|c| c.deprecated = Some(message.to_owned()))
    }

    /// `@computed_field(repr=False)` for the computed field declared last.
    #[must_use]
    pub fn computed_repr(self, repr: bool) -> Self {
        self.last_computed(|c| c.repr = repr)
    }

    /// `@computed_field(json_schema_extra=...)`: the `json_schema_extra` of the computed
    /// field declared last.
    #[must_use]
    pub fn computed_json_schema_extra(self, json_schema_extra: Value) -> Self {
        self.last_computed(|c| c.json_schema_extra = Some(json_schema_extra))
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
            return_type: None,
        });
        self
    }

    /// The return annotation of the field serializer declared last (`def f(...) -> float`).
    #[must_use]
    pub fn serializer_return_type(mut self, return_type: Type) -> Self {
        if let Some(serializer) = self.field_serializers.last_mut() {
            serializer.return_type = Some(return_type);
        }
        self
    }

    /// A private attribute `_<name>: ... = PrivateAttr(default_factory=...)`.
    #[must_use]
    pub fn private_attr(
        self,
        name: &str,
        factory: impl Fn() -> Value + Send + Sync + 'static,
    ) -> Self {
        self.try_private_attr(name, move || Ok(factory()))
    }

    /// A private attribute whose default factory can raise: `model_construct` raises its
    /// exception (`init_private_attributes`), validation too, except a `ValueError` or
    /// `AssertionError`, which becomes the `value_error` or `assertion_error` of the input.
    #[must_use]
    pub fn try_private_attr(
        mut self,
        name: &str,
        factory: impl Fn() -> Result<Value, PyErrorValue> + Send + Sync + 'static,
    ) -> Self {
        self.private.push((name.to_owned(), Arc::new(factory)));
        self
    }

    /// Builds the class and the core schema of each field.
    ///
    /// # Panics
    ///
    /// On a declaration pydantic refuses at class creation, with the exception
    /// [`ModelBuilder::try_build`] returns: an invalid pattern or bound, a constraint the
    /// type takes neither natively nor in a validator, a discriminator on a type that is not
    /// a union of tagged choices, a validator of an unknown field, `validate_by_alias` and
    /// `validate_by_name` both false. Validation, assignment,
    /// construction, copies, repr and dumps of a built class do not panic.
    #[must_use]
    pub fn build(self) -> Arc<ModelClass> {
        self.try_build()
            .unwrap_or_else(|error| panic!("{}: {}", error.class, error.message))
    }

    /// Creates the class, or returns the exception pydantic raises when the class is defined
    /// (see [`ModelBuilder::build`]).
    ///
    /// # Errors
    ///
    /// The exception of a declaration pydantic refuses: `PydanticUserError` for a root model
    /// with an `extra` other than `ignore` in its config, for a validator
    /// of an unknown field or for `validate_by_alias` and `validate_by_name` both false,
    /// `RuntimeError` for a constraint the type cannot take (pydantic's
    /// `apply_known_metadata`), `SchemaError` for an invalid pattern or bound, the errors of
    /// a discriminator, `TypeError` for a default and a default factory of one field
    /// (from two `Field(...)`).
    pub fn try_build(self) -> Result<Arc<ModelClass>, PyErrorValue> {
        // `RootModel.__init_subclass__`, before anything else of the class.
        if self.root && self.config.extra != Extra::Ignore {
            return Err(user_error(
                "root-model-extra",
                "`RootModel` does not support setting `model_config['extra']`".into(),
            ));
        }
        if self.config.validate_by() == (false, false) {
            return Err(user_error(
                "validate-by-alias-and-name-false",
                "At least one of `validate_by_alias` or `validate_by_name` must be set to True."
                    .into(),
            ));
        }
        for validator in &self.field_validators {
            for name in &validator.fields {
                if !(name == "*" || self.fields.iter().any(|(n, _, _)| n == name)) {
                    return Err(PyErrorValue {
                        class: "PydanticUserError".into(),
                        message: format!(
                            "Decorators defined with incorrect fields: {}.{} (use check_fields=False if you're inheriting from the class and intend to add a field)",
                            self.name, validator.name
                        ),
                    });
                }
            }
        }
        let fields = self
            .fields
            .iter()
            .map(|(name, annotation, field)| {
                let field = &field.merged(annotation)?;
                if let Some(path) = field
                    .effective_validation_alias()
                    .into_iter()
                    .flat_map(|alias| alias.paths())
                    .find(|path| path.rest.len() >= MAX_ALIAS_PATH_ITEMS)
                {
                    return Err(crate::errors::not_ported(&format!(
                        "an AliasPath of {} items (field {name:?}); the port declares at most \
                         {MAX_ALIAS_PATH_ITEMS}, and CPython exits on a stack overflow from \
                         10,000 while the class is defined",
                        path.rest.len() + 1
                    )));
                }
                let mut schema =
                    field_schema(annotation, field, &self.config).map_err(|error| {
                        field_schema_error(name, field, self.root, &self.model_validators, error)
                    })?;
                for validator in &self.field_validators {
                    if validator.fields.iter().any(|f| f == name || f == "*") {
                        schema = wrap_validator(schema, &validator.func, &validator.name);
                    }
                }
                Ok(ModelField {
                    name: name.clone(),
                    annotation: annotation.clone(),
                    field: field.clone(),
                    aliases: field
                        .effective_validation_alias()
                        .map(|alias| alias.paths())
                        .unwrap_or_default(),
                    schema,
                    validate_default: field
                        .validate_default
                        .unwrap_or(self.config.validate_default),
                })
            })
            .collect::<Result<Vec<ModelField>, PyErrorValue>>()?;
        // pydantic-core builds the schema once pydantic has generated all of it.
        for model_field in &fields {
            if let Some(error) = build_error(&model_field.schema) {
                return Err(field_schema_error(
                    &model_field.name,
                    &model_field.field,
                    self.root,
                    &self.model_validators,
                    error,
                ));
            }
        }
        // Private attributes belong to instances of subclasses too. A more specific
        // declaration replaces its inherited factory without changing field order.
        let mut private: Vec<(String, FactoryFn)> = Vec::new();
        for (name, factory) in self
            .bases
            .iter()
            .flat_map(|base| &base.private)
            .chain(&self.private)
        {
            if let Some((_, inherited)) = private.iter_mut().find(|(key, _)| key == name) {
                *inherited = Arc::clone(factory);
            } else {
                private.push((name.clone(), Arc::clone(factory)));
            }
        }
        Ok(Arc::new(ModelClass {
            name: self.name,
            module: self.module,
            qualname: self.qualname,
            doc: self.doc,
            bases: self.bases,
            config: self.config,
            root: self.root,
            fields,
            field_validators: self.field_validators,
            model_validators: self.model_validators,
            computed: self.computed,
            field_serializers: self.field_serializers,
            private,
            generic_origin: self.generic_origin,
            class_vars: self.class_vars,
        }))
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

/// The `Field(...)` objects of the top-level `Annotated` of a field's annotation (also of
/// an `Annotated` nested directly in it, which Python flattens), in order.
fn top_level_field_infos(annotation: &Type) -> Vec<FieldInfo> {
    let (_, outer) = top_level_annotated(annotation);
    outer
        .into_iter()
        .filter_map(|meta| match meta {
            Meta::FieldInfo(info) => Some(info),
            _ => None,
        })
        .collect()
}

/// The annotation without its top-level `Annotated`, and the metadata of that `Annotated`
/// (of the innermost first, as Python flattens them).
fn top_level_annotated(annotation: &Type) -> (&Type, Vec<Meta>) {
    let mut outer = Vec::new();
    let mut bare = annotation;
    while let Type::Annotated(inner, metadata) = bare {
        outer.splice(0..0, metadata.iter().cloned());
        bare = inner;
    }
    (bare, outer)
}

/// `FieldInfo.metadata` of a field: the metadata of the assigned `Field(...)`, then of the
/// top-level `Annotated`, a `Field(...)` there as its metadata (its other attributes merged
/// into the field's, see [`Field::merged`]).
fn field_metadata(annotation: &Type, field: &Field) -> Vec<Meta> {
    let (_, outer) = top_level_annotated(annotation);
    let mut metadata = field.all_metadata();
    for meta in outer {
        match meta {
            Meta::FieldInfo(info) => metadata.extend(info.field().all_metadata()),
            other => metadata.push(other),
        }
    }
    metadata
}

/// The core schema of a field: the annotation's with the field's discriminator, then the
/// metadata of `Field(...)` and of the top-level `Annotated`.
fn field_schema(
    annotation: &Type,
    field: &Field,
    config: &Config,
) -> Result<CoreSchema, PyErrorValue> {
    // `_common_field_schema` applies the discriminator to the schema of the type inside
    // (`transform_inner_schema`), before any metadata: a validator wraps the tagged union,
    // `Strict()` meets a tagged union. pydantic moves the metadata of an outer `Annotated`
    // into `FieldInfo.metadata` after the constraints of `Field(...)`, and applies them in
    // that order.
    let (bare, _) = top_level_annotated(annotation);
    let mut schema = type_schema(bare, config)?;
    if let Some(discriminator) = &field.discriminator {
        schema = apply_discriminator(schema, discriminator)?;
    }
    for meta in field_metadata(annotation, field) {
        schema = apply_meta(schema, &meta)?;
    }
    Ok(schema)
}

/// `a == b` of two annotations in Python (`RootModel.__eq__` compares the roots'): the same
/// builtin, the same model, enum, extension type or type variable object, unions as sets
/// of members (`Optional[X]` is `Union[X, None]`), `Annotated` with equal metadata
/// (validators by the identity of the function, a `FieldInfo` by its identity).
#[must_use]
pub fn same_annotation(a: &Type, b: &Type) -> bool {
    fn members(annotation: &Type) -> Option<Vec<&Type>> {
        match annotation {
            Type::Optional(inner) => {
                let mut members = members(inner).unwrap_or_else(|| vec![inner.as_ref()]);
                members.push(&Type::None);
                Some(members)
            }
            Type::Union(items) => Some(
                items
                    .iter()
                    .flat_map(|item| members(item).unwrap_or_else(|| vec![item]))
                    .collect(),
            ),
            _ => None,
        }
    }
    let same_set = |x: &[&Type], y: &[&Type]| {
        x.iter().all(|p| y.iter().any(|q| same_annotation(p, q)))
            && y.iter().all(|q| x.iter().any(|p| same_annotation(p, q)))
    };
    if let (Some(x), Some(y)) = (members(a), members(b)) {
        return same_set(&x, &y);
    }
    match (a, b) {
        (Type::Any, Type::Any)
        | (Type::None, Type::None)
        | (Type::Bool, Type::Bool)
        | (Type::StrictBool, Type::StrictBool)
        | (Type::Int, Type::Int)
        | (Type::Float, Type::Float)
        | (Type::Str, Type::Str)
        | (Type::Bytes, Type::Bytes) => true,
        (Type::Literal(x), Type::Literal(y)) => {
            x.iter().all(|v| y.iter().any(|w| py_eq(v, w)))
                && y.iter().all(|w| x.iter().any(|v| py_eq(v, w)))
        }
        (Type::Enum(x), Type::Enum(y)) => Arc::ptr_eq(x, y),
        (Type::Model(x), Type::Model(y)) => Arc::ptr_eq(x, y),
        (Type::TypeVar(x), Type::TypeVar(y)) => Arc::ptr_eq(x, y),
        (Type::Ext(x), Type::Ext(y)) => std::ptr::addr_eq(Arc::as_ptr(x), Arc::as_ptr(y)),
        (Type::List(x), Type::List(y))
        | (Type::TupleOf(x), Type::TupleOf(y))
        | (Type::Set(x), Type::Set(y))
        | (Type::FrozenSet(x), Type::FrozenSet(y))
        | (Type::Bare(x), Type::Bare(y)) => same_annotation(x, y),
        (Type::Tuple(x), Type::Tuple(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_annotation(p, q))
        }
        (Type::Dict(k, v), Type::Dict(l, w)) => same_annotation(k, l) && same_annotation(v, w),
        (Type::Annotated(x, m), Type::Annotated(y, n)) => {
            same_annotation(x, y)
                && m.len() == n.len()
                && m.iter().zip(n).all(|(p, q)| same_meta(p, q))
        }
        _ => false,
    }
}

/// `a == b` of two items of `Annotated` metadata: constraints by value, validators by the
/// identity of the function, a `FieldInfo` by its identity.
fn same_meta(a: &Meta, b: &Meta) -> bool {
    let same_fn = |x: *const (), y: *const ()| std::ptr::addr_eq(x, y);
    match (a, b) {
        (Meta::Strict(x), Meta::Strict(y)) => x == y,
        (Meta::Gt(x), Meta::Gt(y))
        | (Meta::Ge(x), Meta::Ge(y))
        | (Meta::Lt(x), Meta::Lt(y))
        | (Meta::Le(x), Meta::Le(y))
        | (Meta::MultipleOf(x), Meta::MultipleOf(y)) => py_eq(x, y),
        (Meta::MinLen(x), Meta::MinLen(y)) | (Meta::MaxLen(x), Meta::MaxLen(y)) => x == y,
        (
            Meta::General {
                pattern: p,
                strip_whitespace: s,
                allow_inf_nan: i,
            },
            Meta::General {
                pattern: q,
                strip_whitespace: t,
                allow_inf_nan: j,
            },
        ) => (p, s, i) == (q, t, j),
        (Meta::Before(x, _), Meta::Before(y, _))
        | (Meta::After(x, _), Meta::After(y, _))
        | (Meta::Plain(x, _), Meta::Plain(y, _)) => {
            same_fn(Arc::as_ptr(x).cast::<()>(), Arc::as_ptr(y).cast::<()>())
        }
        (Meta::Wrap(x, _), Meta::Wrap(y, _)) => {
            same_fn(Arc::as_ptr(x).cast::<()>(), Arc::as_ptr(y).cast::<()>())
        }
        (Meta::Discriminator(x), Meta::Discriminator(y)) => x == y,
        (Meta::FieldInfo(x), Meta::FieldInfo(y)) => x.is_same(y),
        (Meta::StringConstraints(x), Meta::StringConstraints(y)) => x == y,
        _ => false,
    }
}

/// The core schema of an annotation (`generate_schema`).
///
/// # Errors
///
/// The exception pydantic raises for a declaration it refuses (see
/// [`ModelBuilder::try_build`]).
pub(crate) fn type_schema(annotation: &Type, config: &Config) -> Result<CoreSchema, PyErrorValue> {
    let strict = config.strict;
    Ok(match annotation {
        Type::Any => CoreSchema::Any,
        Type::TypeVar(var) => match (&var.bound, var.constraints.as_slice()) {
            (Some(bound), _) => type_schema(bound, config)?,
            (None, []) => CoreSchema::Any,
            (None, constraints) => type_schema(&Type::Union(constraints.to_vec()), config)?,
        },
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
        Type::Bytes => CoreSchema::Bytes {
            strict,
            lengths: Lengths::default(),
        },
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
        Type::Optional(inner) => CoreSchema::Nullable(Box::new(type_schema(inner, config)?)),
        Type::Union(members) => {
            let nullable = members.iter().any(|m| matches!(m, Type::None));
            let mut choices: Vec<CoreSchema> = members
                .iter()
                .filter(|m| !matches!(m, Type::None))
                .map(|m| type_schema(m, config))
                .collect::<Result<_, _>>()?;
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
            item: Box::new(type_schema(item, config)?),
            lengths: Lengths::default(),
            strict,
        },
        Type::Tuple(items) => CoreSchema::Tuple {
            items: items
                .iter()
                .map(|t| type_schema(t, config))
                .collect::<Result<_, _>>()?,
            variadic: None,
            lengths: Lengths::default(),
            strict,
        },
        Type::TupleOf(item) => CoreSchema::Tuple {
            items: vec![type_schema(item, config)?],
            variadic: Some(0),
            lengths: Lengths::default(),
            strict,
        },
        Type::Set(item) => CoreSchema::Set {
            item: Box::new(type_schema(item, config)?),
            lengths: Lengths::default(),
            strict,
            frozen: false,
        },
        Type::FrozenSet(item) => CoreSchema::Set {
            item: Box::new(type_schema(item, config)?),
            lengths: Lengths::default(),
            strict,
            frozen: true,
        },
        Type::Bare(form) => type_schema(form, config)?,
        Type::Dict(key, value) => CoreSchema::Dict {
            key: Box::new(type_schema(key, config)?),
            value: Box::new(type_schema(value, config)?),
            lengths: Lengths::default(),
            strict,
        },
        Type::Model(class) => CoreSchema::Model(Arc::clone(class)),
        Type::Annotated(inner, metadata) => {
            let mut schema = type_schema(inner, config)?;
            for meta in metadata {
                schema = apply_meta(schema, meta)?;
            }
            schema
        }
        Type::Ext(ext) => ext.core_schema(),
    })
}

/// An exception pydantic raises when a class is defined.
fn declaration_error(class: &str, message: String) -> PyErrorValue {
    PyErrorValue {
        class: class.into(),
        message,
    }
}

/// The `SchemaError` of pydantic-core for a schema it cannot build: the innermost cause of
/// the message (pydantic nests it in the names of the model and the field).
fn schema_error(validator: &str, cause: &str) -> PyErrorValue {
    declaration_error(
        "SchemaError",
        format!("Error building \"{validator}\" validator:\n  {cause}"),
    )
}

/// The `SchemaError` of an int or float schema for `multiple_of` that is not positive.
fn multiple_of_error(validator: &str) -> PyErrorValue {
    schema_error(
        validator,
        "ValueError: 'multiple_of' must be a finite number greater than 0",
    )
}

/// The `SchemaError` of a field as `create_model` and a class statement raise it: the error
/// of the field's schema inside its default, the field, the model's fields and the model,
/// with the model validators of `mode="before"` around the fields and the others around
/// the model, each in definition order. A root model has neither the fields nor the default.
fn field_schema_error(
    name: &str,
    field: &Field,
    root: bool,
    validators: &[ModelValidator],
    error: PyErrorValue,
) -> PyErrorValue {
    if error.class != "SchemaError" {
        return error;
    }
    let mut error = error;
    if !root {
        if !matches!(field.default, Default::Required) {
            error = enclosing_error("default", error);
        }
        error = declaration_error(
            "SchemaError",
            format!("Field \"{name}\":\n  SchemaError: {}", error.message),
        );
        error = enclosing_error("model-fields", error);
    }
    for validator in validators {
        if matches!(validator.func, ModelValidatorFn::Before(_)) {
            error = enclosing_error("function-before", error);
        }
    }
    error = enclosing_error("model", error);
    for validator in validators {
        error = match validator.func {
            ModelValidatorFn::Before(_) => error,
            ModelValidatorFn::After(_) | ModelValidatorFn::AfterInPlace(_) => {
                enclosing_error("function-after", error)
            }
            ModelValidatorFn::Wrap(_) => enclosing_error("function-wrap", error),
        };
    }
    error
}

/// The `RuntimeError` of `apply_known_metadata` for a constraint that neither the schema nor
/// an after validator can take (`strict` on a union, `allow_inf_nan=True` on an int).
fn cannot_apply(constraint: &str, schema: &CoreSchema) -> PyErrorValue {
    declaration_error(
        "RuntimeError",
        format!(
            "Unable to apply constraint '{constraint}' to schema of type '{}'",
            schema.schema_type()
        ),
    )
}

/// Returns an int of a constraint, converted as pydantic-core's int schema converts it: by
/// lax int validation (`ge=0.0` and `gt="1"` become ints; `gt=1.5`, a float beyond `i64`
/// and a str that is no int fail).
fn constraint_int(bound: &Value, key: &str) -> Result<Int, PyErrorValue> {
    crate::validate::lax_int(bound).ok_or_else(|| {
        schema_error(
            "int",
            &format!("ValueError: '{key}' must be coercible to an integer"),
        )
    })
}

/// Returns a float of a constraint as pydantic-core takes it (`PyFloat_AsDouble`, the
/// float protocol): a float, an int (`OverflowError` beyond the floats), a bool, a member of
/// an int enum through its int; a str, also of a str enum, is no real number.
fn constraint_float(bound: &Value) -> Result<f64, PyErrorValue> {
    match bound {
        Value::Enum(member) if member.class.kind.is_int() => constraint_float(member.value()),
        Value::Float(float) => Ok(*float),
        Value::Int(int) => int
            .to_f64()
            .filter(|float| float.is_finite())
            .ok_or_else(|| {
                schema_error("float", "OverflowError: int too large to convert to float")
            }),
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        other => Err(schema_error(
            "float",
            &format!("TypeError: must be real number, not {}", other.type_name()),
        )),
    }
}

/// Applies `meta` one part at a time where it holds more than one part of the general
/// metadata (`pattern`, `strip_whitespace`, `allow_inf_nan`), as pydantic takes each
/// constraint on its own.
fn general_parts(meta: &Meta) -> Option<Vec<Meta>> {
    let Meta::General {
        pattern,
        strip_whitespace,
        allow_inf_nan,
    } = meta
    else {
        return None;
    };
    // The order of the attributes of `_PydanticGeneralMetadata` (`strip_whitespace` before
    // `pattern` in `StringConstraints.__iter__`): after a validator each is a chain step.
    let parts = [
        strip_whitespace.map(|s| Meta::General {
            pattern: None,
            strip_whitespace: Some(s),
            allow_inf_nan: None,
        }),
        pattern.clone().map(|p| Meta::General {
            pattern: Some(p),
            strip_whitespace: None,
            allow_inf_nan: None,
        }),
        allow_inf_nan.map(|a| Meta::General {
            pattern: None,
            strip_whitespace: None,
            allow_inf_nan: Some(a),
        }),
    ];
    let parts: Vec<Meta> = parts.into_iter().flatten().collect();
    (parts.len() != 1).then_some(parts)
}

/// The key of a constraint pydantic-core converts when it builds the schema.
fn meta_key(meta: &Meta) -> Option<&'static str> {
    match meta {
        Meta::Gt(_) => Some("gt"),
        Meta::Ge(_) => Some("ge"),
        Meta::Lt(_) => Some("lt"),
        Meta::Le(_) => Some("le"),
        Meta::MultipleOf(_) => Some("multiple_of"),
        Meta::General {
            pattern: Some(_), ..
        } => Some("pattern"),
        _ => None,
    }
}

/// The position of a constraint's key in the order pydantic-core's int and float schemas
/// convert them (`multiple_of`, `le`, `lt`, `ge`, `gt`).
fn build_rank(key: &str) -> u8 {
    match key {
        "multiple_of" => 0,
        "le" => 1,
        "lt" => 2,
        "ge" => 3,
        "gt" => 4,
        _ => 5,
    }
}

/// `schema` with the `SchemaError` of a refused constraint.
fn refused(schema: CoreSchema, key: &str, error: PyErrorValue) -> CoreSchema {
    CoreSchema::Refused(Box::new(RefusedSchema {
        schema,
        errors: vec![(key.to_owned(), error)],
    }))
}

/// Applies one item of metadata (see [`apply_meta_checked`]). A `SchemaError`, which
/// pydantic-core raises when it builds the finished schema, does not raise here: the
/// schema without the constraint is kept with it ([`CoreSchema::Refused`]), so that
/// pydantic's own exceptions of the rest of the declaration come first.
fn apply_meta(schema: CoreSchema, meta: &Meta) -> Result<CoreSchema, PyErrorValue> {
    if matches!(meta, Meta::FieldInfo(_) | Meta::StringConstraints(_)) {
        let mut schema = schema;
        for item in meta.expanded() {
            schema = apply_meta(schema, &item)?;
        }
        return Ok(schema);
    }
    if let Some(parts) = general_parts(meta) {
        let mut schema = schema;
        for part in &parts {
            schema = apply_meta(schema, part)?;
        }
        return Ok(schema);
    }
    if let (
        Some(key),
        Meta::Gt(bound)
        | Meta::Ge(bound)
        | Meta::Lt(bound)
        | Meta::Le(bound)
        | Meta::MultipleOf(bound),
    ) = (meta_key(meta), meta)
        && let Value::Ext(ext) = bound
    {
        // pydantic converts, compares and divides by the bound through its numeric
        // protocol (`Decimal('2')` on an int, a float and `Any`), which `ExtObject` has not.
        return Err(crate::errors::not_ported(&format!(
            "the bound {key}={} of the extension type {}",
            ext.0.repr(),
            ext.0.type_name()
        )));
    }
    let wraps = matches!(
        meta,
        Meta::Discriminator(_)
            | Meta::Before(..)
            | Meta::After(..)
            | Meta::Wrap(..)
            | Meta::Plain(..)
    );
    let fallback = schema.clone();
    let applied = match schema {
        CoreSchema::Refused(refused) if !wraps => apply_to_refused(*refused, meta),
        schema => apply_meta_checked(schema, meta),
    };
    match applied {
        Err(error) if error.class == "SchemaError" => {
            Ok(refused(fallback, meta_key(meta).unwrap_or(""), error))
        }
        other => other,
    }
}

/// Applies `meta` to a schema with refused constraints: a constraint the schema takes
/// itself goes into it and replaces a refused one of its key; a validator around it wraps
/// the refused schema.
fn apply_to_refused(refused: RefusedSchema, meta: &Meta) -> Result<CoreSchema, PyErrorValue> {
    let RefusedSchema { schema, mut errors } = refused;
    let wrapper = matches!(
        schema,
        CoreSchema::Before { .. } | CoreSchema::After { .. } | CoreSchema::Wrap { .. }
    );
    let kind = std::mem::discriminant(&schema);
    let (applied, new_errors) = match apply_meta(schema.clone(), meta)? {
        CoreSchema::Refused(refused) => (refused.schema, refused.errors),
        applied => (applied, Vec::new()),
    };
    if std::mem::discriminant(&applied) == kind && (!wrapper || matches!(meta, Meta::Strict(_))) {
        if let Some(key) = meta_key(meta) {
            errors.retain(|(refused_key, _)| refused_key != key);
        }
        errors.extend(new_errors);
        if errors.is_empty() {
            return Ok(applied);
        }
        return Ok(CoreSchema::Refused(Box::new(RefusedSchema {
            schema: applied,
            errors,
        })));
    }
    python_constraint(
        CoreSchema::Refused(Box::new(RefusedSchema { schema, errors })),
        meta,
    )
}

/// Wraps a `SchemaError` in the validator `name` that builds the schema it comes from.
fn enclosing_error(name: &str, error: PyErrorValue) -> PyErrorValue {
    if error.class != "SchemaError" {
        return error;
    }
    schema_error(name, &format!("SchemaError: {}", error.message))
}

/// The `SchemaError` pydantic-core raises when it builds `schema`: the first refused
/// schema in the order it builds them (inner validators first, a dict's keys before its
/// values), inside the name of each validator around it.
pub(crate) fn build_error(schema: &CoreSchema) -> Option<PyErrorValue> {
    let first = |name: &str, children: &mut dyn Iterator<Item = &CoreSchema>| {
        let mut found = None;
        for child in children {
            found = build_error(child);
            if found.is_some() {
                break;
            }
        }
        found.map(|error| enclosing_error(name, error))
    };
    match schema {
        CoreSchema::Refused(refused) => build_error(&refused.schema).or_else(|| {
            refused
                .errors
                .iter()
                .min_by_key(|(key, _)| build_rank(key))
                .map(|(_, error)| error.clone())
        }),
        CoreSchema::Nullable(inner) => first("nullable", &mut std::iter::once(&**inner)),
        CoreSchema::Union { choices, .. } => first("union", &mut choices.iter()),
        CoreSchema::Tagged { choices, .. } => first(
            "tagged-union",
            &mut choices.iter().map(|(_, choice)| choice),
        ),
        CoreSchema::List { item, .. } => first("list", &mut std::iter::once(&**item)),
        CoreSchema::Set { item, frozen, .. } => first(
            if *frozen { "frozenset" } else { "set" },
            &mut std::iter::once(&**item),
        ),
        CoreSchema::Tuple { items, .. } => first("tuple", &mut items.iter()),
        CoreSchema::Dict { key, value, .. } => first("dict", &mut [&**key, &**value].into_iter()),
        CoreSchema::Before { inner, .. } => {
            first("function-before", &mut std::iter::once(&**inner))
        }
        CoreSchema::After { inner, .. } => first("function-after", &mut std::iter::once(&**inner)),
        CoreSchema::Wrap { inner, .. } => first("function-wrap", &mut std::iter::once(&**inner)),
        CoreSchema::Chain(steps) => first("chain", &mut steps.iter()),
        CoreSchema::LaxOrStrict {
            lax, strict_schema, ..
        } => first("lax-or-strict", &mut [&**lax, &**strict_schema].into_iter()),
        CoreSchema::JsonOrPython { json, python } => {
            first("json-or-python", &mut [&**json, &**python].into_iter())
        }
        _ => None,
    }
}

/// Applies one item of metadata to a schema (`_apply_single_annotation` and
/// `apply_known_metadata`): natively where the schema takes the constraint, else in an after
/// validator or a chain of `_validators.py`.
///
/// # Errors
///
/// The exception pydantic raises when the class is defined, for a constraint neither way
/// takes or an invalid pattern or bound.
#[allow(
    clippy::too_many_lines,
    reason = "one arm per constraint, as pydantic's table"
)]
fn apply_meta_checked(schema: CoreSchema, meta: &Meta) -> Result<CoreSchema, PyErrorValue> {
    if let Some(parts) = general_parts(meta) {
        let mut schema = schema;
        for part in &parts {
            schema = apply_meta(schema, part)?;
        }
        return Ok(schema);
    }
    match meta {
        Meta::Discriminator(discriminator) => return apply_discriminator(schema, discriminator),
        Meta::Before(func, name) => {
            return Ok(CoreSchema::Before {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            });
        }
        Meta::After(func, name) => {
            return Ok(CoreSchema::After {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            });
        }
        Meta::Wrap(func, name) => {
            return Ok(CoreSchema::Wrap {
                func: Arc::clone(func),
                name: name.clone(),
                inner: Box::new(schema),
            });
        }
        Meta::Plain(func, name) => {
            return Ok(CoreSchema::Plain {
                func: Arc::clone(func),
                name: name.clone(),
            });
        }
        _ => {}
    }
    Ok(match schema {
        CoreSchema::Nullable(inner) => CoreSchema::Nullable(Box::new(apply_meta(*inner, meta)?)),
        CoreSchema::Before { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::Before {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)?),
            }
        }
        CoreSchema::After { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::After {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)?),
            }
        }
        CoreSchema::Wrap { func, name, inner } if matches!(meta, Meta::Strict(_)) => {
            CoreSchema::Wrap {
                func,
                name,
                inner: Box::new(apply_meta(*inner, meta)?),
            }
        }
        CoreSchema::Int { strict, mut bounds } => {
            let strict = match meta {
                Meta::Strict(s) => *s,
                Meta::Gt(v) => {
                    bounds.gt = Some(constraint_int(v, "gt")?);
                    strict
                }
                Meta::Ge(v) => {
                    bounds.ge = Some(constraint_int(v, "ge")?);
                    strict
                }
                Meta::Lt(v) => {
                    bounds.lt = Some(constraint_int(v, "lt")?);
                    strict
                }
                Meta::Le(v) => {
                    bounds.le = Some(constraint_int(v, "le")?);
                    strict
                }
                Meta::MultipleOf(v) => {
                    let multiple_of = constraint_int(v, "multiple_of")?;
                    if !num_traits::Signed::is_positive(&multiple_of.to_big()) {
                        return Err(multiple_of_error("int"));
                    }
                    bounds.multiple_of = Some(multiple_of);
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
                    bounds.gt = Some(constraint_float(v)?);
                    strict
                }
                Meta::Ge(v) => {
                    bounds.ge = Some(constraint_float(v)?);
                    strict
                }
                Meta::Lt(v) => {
                    bounds.lt = Some(constraint_float(v)?);
                    strict
                }
                Meta::Le(v) => {
                    bounds.le = Some(constraint_float(v)?);
                    strict
                }
                Meta::MultipleOf(v) => {
                    let multiple_of = constraint_float(v)?;
                    if !(multiple_of.is_finite() && multiple_of > 0.0) {
                        return Err(multiple_of_error("float"));
                    }
                    bounds.multiple_of = Some(multiple_of);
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
                            .map_err(|e| schema_error("str", &format!("SchemaError: {e}")))?;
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
        CoreSchema::Bytes {
            strict,
            mut lengths,
        } => match meta {
            Meta::Strict(_) | Meta::MinLen(_) | Meta::MaxLen(_) => {
                let strict = length_meta(meta, &mut lengths, strict);
                CoreSchema::Bytes { strict, lengths }
            }
            other => return python_constraint(CoreSchema::Bytes { strict, lengths }, other),
        },
        CoreSchema::List {
            item,
            mut lengths,
            strict,
        } if is_length_meta(meta) => {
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
        } if is_length_meta(meta) => {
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
            frozen,
        } if is_length_meta(meta) => {
            let strict = length_meta(meta, &mut lengths, strict);
            CoreSchema::Set {
                item,
                lengths,
                strict,
                frozen,
            }
        }
        CoreSchema::Dict {
            key,
            value,
            mut lengths,
            strict,
        } if is_length_meta(meta) => {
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
            other => return python_constraint(CoreSchema::Bool { strict }, other),
        },
        CoreSchema::Enum { class, strict } => match meta {
            Meta::Strict(s) => CoreSchema::Enum { class, strict: *s },
            other => return python_constraint(CoreSchema::Enum { class, strict }, other),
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
            other => {
                return python_constraint(
                    CoreSchema::LaxOrStrict {
                        lax,
                        strict_schema,
                        strict,
                    },
                    other,
                );
            }
        },
        CoreSchema::Custom(custom) if matches!(meta, Meta::Strict(_)) => {
            let strict = matches!(meta, Meta::Strict(true));
            match custom.with_strict(strict) {
                Some(custom) => CoreSchema::Custom(custom),
                None => return Err(cannot_apply("strict", &CoreSchema::Custom(custom))),
            }
        }
        // pydantic sets `strict` on the model schema, which pydantic-core 2.50.5 does not
        // read (the fields take the strictness of the model's config).
        CoreSchema::Model(class) if matches!(meta, Meta::Strict(_)) => CoreSchema::Model(class),
        other => return python_constraint(other, meta),
    })
}

/// Whether a container schema takes `meta` itself.
fn is_length_meta(meta: &Meta) -> bool {
    matches!(meta, Meta::Strict(_) | Meta::MinLen(_) | Meta::MaxLen(_))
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
        _ => strict,
    }
}

/// `_safe_repr` of a bound in the context of a known error: an int, float or str as it is,
/// the repr of anything else.
fn safe_repr(bound: &Value) -> Value {
    match bound {
        Value::Int(_) | Value::Float(_) | Value::Str(_) | Value::Bool(_) => bound.clone(),
        // A member of an int or str enum is an instance of `int` or `str`.
        Value::Enum(member) if member.class.kind.is_int() || member.class.kind.is_str() => {
            bound.clone()
        }
        other => Value::Str(other.repr()),
    }
}

/// The `PydanticKnownError` of a validator of `_validators.py` for `value` (the bound in
/// its context through `_safe_repr`); the `TypeError` of a context that is no `Number`
/// turns into the validator's own `TypeError`, as its `except TypeError` catches it.
fn known_error(type_name: &str, key: &str, bound: &Value, value: &Value) -> Result<Value, FnError> {
    match crate::errors::ErrorKind::known_number(type_name, key, safe_repr(bound)) {
        Ok(kind) => Err(FnError::Known(Box::new(kind))),
        Err(_) => Err(unable_to_apply(key, value)),
    }
}

/// `TypeError: Unable to apply constraint '{key}' to supplied value {value}` of the
/// validators of `_validators.py`.
/// The f-string formats `value` with `str`: what that raises leaves the validator instead,
/// a `ValueError` as a `value_error` and an `AssertionError` as an `assertion_error`, as of
/// every function validator.
fn unable_to_apply(key: &str, value: &Value) -> FnError {
    match value.try_str() {
        Ok(text) => FnError::Other(PyErrorValue {
            class: "TypeError".into(),
            message: format!("Unable to apply constraint '{key}' to supplied value {text}"),
        }),
        Err(error) => raised_in_validator(error),
    }
}

/// An exception raised in a function validator: a `ValueError` as a `value_error`, an
/// `AssertionError` as an `assertion_error`, any other as it is.
fn raised_in_validator(error: PyErrorValue) -> FnError {
    match error.class.as_str() {
        "ValueError" => FnError::Value(error.message),
        "AssertionError" => FnError::Assertion(error.message),
        _ => FnError::Other(error),
    }
}

/// The repr of a bound, which pydantic-core takes to name the after validator of
/// `_validators.py` (the repr of its `functools.partial`): what it raises (an int past 4300
/// digits).
pub(crate) fn bound_repr_error(meta: &Meta) -> Option<PyErrorValue> {
    let (Meta::Gt(bound)
    | Meta::Ge(bound)
    | Meta::Lt(bound)
    | Meta::Le(bound)
    | Meta::MultipleOf(bound)) = meta
    else {
        return None;
    };
    match bound {
        Value::Int(int) => crate::value::int_digit_limit(int).err(),
        other => other.try_repr().err(),
    }
}

/// What `repr` of a type raises: the repr of a bound of its metadata, in the order
/// `typing` writes them (an `Annotated` type before its metadata).
pub(crate) fn type_repr_error(annotation: &Type) -> Option<PyErrorValue> {
    match annotation {
        Type::Optional(inner)
        | Type::List(inner)
        | Type::TupleOf(inner)
        | Type::Set(inner)
        | Type::FrozenSet(inner)
        | Type::Bare(inner) => type_repr_error(inner),
        Type::Union(members) | Type::Tuple(members) => members.iter().find_map(type_repr_error),
        Type::Dict(key, value) => type_repr_error(key).or_else(|| type_repr_error(value)),
        Type::Annotated(inner, metadata) => type_repr_error(inner).or_else(|| {
            metadata
                .iter()
                .flat_map(Meta::expanded)
                .find_map(|meta| bound_repr_error(&meta))
        }),
        _ => None,
    }
}

/// See [`python_constraint_checked`]. A bound whose repr raises refuses the after
/// validator: pydantic-core names it by that repr.
fn python_constraint(schema: CoreSchema, meta: &Meta) -> Result<CoreSchema, PyErrorValue> {
    let repr_error = bound_repr_error(meta);
    let schema = python_constraint_checked(schema, meta)?;
    Ok(match repr_error {
        Some(error) => refused(
            schema,
            "",
            schema_error(
                "function-after",
                &format!("{}: {}", error.class, error.message),
            ),
        ),
        None => schema,
    })
}

/// A constraint the schema cannot take: pydantic wraps the schema in an after validator of
/// `_validators.py`, or in a chain with a wrapped str schema for `pattern` and
/// `strip_whitespace` (`apply_known_metadata`).
///
/// # Errors
///
/// `RuntimeError` for `strict` and `allow_inf_nan=True`, which neither way takes.
#[allow(
    clippy::too_many_lines,
    reason = "one arm per validator of _validators.py"
)]
fn python_constraint_checked(schema: CoreSchema, meta: &Meta) -> Result<CoreSchema, PyErrorValue> {
    use crate::value::{CompareOp, try_py_compare};
    let after = |name: &str, func: ValidatorFn, schema: CoreSchema| CoreSchema::After {
        func,
        name: name.into(),
        inner: Box::new(schema),
    };
    // `if not (x > gt): raise PydanticKnownError(...)` inside `try`, which turns a
    // `TypeError` into its own; another exception leaves the validator as it is.
    let numeric = |type_name: &'static str, key: &'static str, bound: &Value, op: CompareOp| {
        let bound = bound.clone();
        let func: ValidatorFn =
            Arc::new(
                move |value: &Value, _| match try_py_compare(value, &bound, op) {
                    Ok(true) => Ok(value.clone()),
                    Ok(false) => known_error(type_name, key, &bound, value),
                    Err(error) if error.class == "TypeError" => Err(unable_to_apply(key, value)),
                    Err(error) => Err(raised_in_validator(error)),
                },
            );
        func
    };
    Ok(match meta {
        Meta::Gt(v) => after(
            "greater_than_validator",
            numeric("greater_than", "gt", v, CompareOp::Gt),
            schema,
        ),
        Meta::Ge(v) => after(
            "greater_than_or_equal_validator",
            numeric("greater_than_equal", "ge", v, CompareOp::Ge),
            schema,
        ),
        Meta::Lt(v) => after(
            "less_than_validator",
            numeric("less_than", "lt", v, CompareOp::Lt),
            schema,
        ),
        Meta::Le(v) => after(
            "less_than_or_equal_validator",
            numeric("less_than_equal", "le", v, CompareOp::Le),
            schema,
        ),
        Meta::MultipleOf(v) => {
            let bound = v.clone();
            after(
                "multiple_of_validator",
                Arc::new(move |value: &Value, _| match py_mod_truthy(value, &bound) {
                    Ok(false) => Ok(value.clone()),
                    Ok(true) => known_error("multiple_of", "multiple_of", &bound, value),
                    Err(ModError::Type) => Err(unable_to_apply("multiple_of", value)),
                    // The `ValueError` of a str's formatting becomes a `value_error`.
                    Err(ModError::Raised(error)) if error.class == "ValueError" => {
                        Err(FnError::Value(error.message))
                    }
                    Err(ModError::Raised(error)) => Err(FnError::Other(error)),
                }),
                schema,
            )
        }
        Meta::MinLen(n) => {
            let min_length = *n;
            after(
                "min_length_validator",
                Arc::new(move |value: &Value, _| match py_len(value) {
                    Some(length) if length >= min_length => Ok(value.clone()),
                    Some(length) => Err(FnError::Known(Box::new(crate::errors::ErrorKind::new(
                        "too_short",
                        vec![
                            ("field_type", Value::Str("Value".into())),
                            ("min_length", usize_value(min_length)),
                            ("actual_length", usize_value(length)),
                        ],
                    )))),
                    None => Err(unable_to_apply("min_length", value)),
                }),
                schema,
            )
        }
        Meta::MaxLen(n) => {
            let max_length = *n;
            after(
                "max_length_validator",
                Arc::new(move |value: &Value, _| match py_len(value) {
                    Some(length) if length <= max_length => Ok(value.clone()),
                    Some(length) => Err(FnError::Known(Box::new(crate::errors::ErrorKind::new(
                        "too_long",
                        vec![
                            ("field_type", Value::Str("Value".into())),
                            ("max_length", usize_value(max_length)),
                            ("actual_length", usize_value(length)),
                        ],
                    )))),
                    None => Err(unable_to_apply("max_length", value)),
                }),
                schema,
            )
        }
        Meta::General {
            allow_inf_nan: Some(false),
            ..
        } => after(
            "forbid_inf_nan_check",
            // `math.isnan` and `math.isinf` of the value, a member of an int enum by its int;
            // the value is returned as it is.
            Arc::new(|value: &Value, _| match int_or_str_value(value) {
                Value::Float(f) if !f.is_finite() => Err(FnError::Known(Box::new(
                    crate::errors::ErrorKind::simple("finite_number"),
                ))),
                Value::Float(_) | Value::Bool(_) => Ok(value.clone()),
                Value::Int(int) if int.to_f64().is_some_and(f64::is_finite) => Ok(value.clone()),
                Value::Int(_) => Err(FnError::Other(PyErrorValue {
                    class: "OverflowError".into(),
                    message: "int too large to convert to float".into(),
                })),
                _ => Err(FnError::Other(PyErrorValue {
                    class: "TypeError".into(),
                    message: format!("must be real number, not {}", value.type_name()),
                })),
            }),
            schema,
        ),
        Meta::General {
            allow_inf_nan: Some(true),
            ..
        } => return Err(cannot_apply("allow_inf_nan", &schema)),
        Meta::General {
            pattern,
            strip_whitespace,
            allow_inf_nan: None,
        } => {
            let (constraint, str_meta) = match (pattern, strip_whitespace) {
                (Some(_), _) => ("pattern", meta.clone()),
                (None, Some(_)) => ("strip_whitespace", meta.clone()),
                (None, None) => return Ok(schema),
            };
            let str_schema = apply_meta(
                CoreSchema::Str {
                    strict: false,
                    constraints: StrConstraints::default(),
                },
                &str_meta,
            )
            .map_err(|error| {
                declaration_error(
                    &error.class,
                    format!(
                        "Error building \"chain\" validator:\n  SchemaError: Error building \"function-wrap\" validator:\n  SchemaError: {}",
                        error.message
                    ),
                )
            })?;
            let schema_type = schema.schema_type();
            let wrap: WrapFn = Arc::new(move |value: &Value, handler: &mut Handler<'_>, _| {
                match handler.call(value) {
                    Err(FnError::Validation(lines))
                        if lines
                            .first()
                            .is_some_and(|line| line.kind.type_name.contains("type")) =>
                    {
                        Err(FnError::Other(PyErrorValue {
                            class: "TypeError".into(),
                            message: format!(
                                "Unable to apply constraint '{constraint}' to supplied value {} for schema of type '{schema_type}'",
                                value.str()
                            ),
                        }))
                    }
                    result => result,
                }
            });
            let step = CoreSchema::Wrap {
                func: wrap,
                name: "_apply_constraint_with_incompatibility_info".into(),
                inner: Box::new(str_schema),
            };
            match schema {
                CoreSchema::Chain(mut steps) => {
                    steps.push(step);
                    CoreSchema::Chain(steps)
                }
                other => CoreSchema::Chain(vec![other, step]),
            }
        }
        Meta::Strict(_) => return Err(cannot_apply("strict", &schema)),
        // Validators, discriminators and grouped metadata are applied before.
        Meta::Before(..)
        | Meta::After(..)
        | Meta::Wrap(..)
        | Meta::Plain(..)
        | Meta::Discriminator(_)
        | Meta::FieldInfo(_)
        | Meta::StringConstraints(_) => return apply_meta(schema, meta),
    })
}

fn usize_value(n: usize) -> Value {
    Value::Int(Int::Small(i64::try_from(n).unwrap_or(i64::MAX)))
}

/// The int or str of a member of an enum that is an int or a str (a subclass of the type,
/// which the operators of `_validators.py` see as such), else the value.
fn int_or_str_value(value: &Value) -> &Value {
    match value {
        Value::Enum(member) if member.class.kind.is_int() || member.class.kind.is_str() => {
            member.value()
        }
        other => other,
    }
}

/// `len(value)`, `None` for a value without a length (`TypeError`).
fn py_len(value: &Value) -> Option<usize> {
    match int_or_str_value(value) {
        Value::Str(text) => Some(text.chars().count()),
        Value::Bytes(bytes) => Some(bytes.len()),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Some(items.len())
        }
        Value::Dict(dict) => Some(dict.len()),
        _ => None,
    }
}

/// Why `value % bound` failed.
enum ModError {
    /// `TypeError`: the operands do not support `%`.
    Type,
    /// Another exception (`ZeroDivisionError`).
    Raised(PyErrorValue),
}

/// `bool(value % bound)`: numbers by their remainder, a str or bytes by printf-style
/// formatting with `bound` as its one argument ([`printf_truthy`]); `TypeError` for anything
/// else.
fn py_mod_truthy(value: &Value, bound: &Value) -> Result<bool, ModError> {
    let (value, bound) = (int_or_str_value(value), int_or_str_value(bound));
    match value {
        Value::Str(text) => {
            let codes: Vec<u32> = text.chars().map(u32::from).collect();
            return printf_truthy(&codes, false, bound);
        }
        Value::Bytes(bytes) => {
            let codes: Vec<u32> = bytes.iter().map(|byte| u32::from(*byte)).collect();
            return printf_truthy(&codes, true, bound);
        }
        _ => {}
    }
    let int = |v: &Value| match v {
        Value::Int(int) => Some(int.to_big()),
        Value::Bool(b) => Some(num_bigint::BigInt::from(u8::from(*b))),
        _ => None,
    };
    // `float(int)` of an operand: `OverflowError` for an int beyond the floats.
    let float = |v: &Value| match v {
        Value::Float(f) => Some(Ok(*f)),
        Value::Int(int) => Some(int.to_f64().filter(|f| f.is_finite()).ok_or_else(|| {
            ModError::Raised(PyErrorValue {
                class: "OverflowError".into(),
                message: "int too large to convert to float".into(),
            })
        })),
        Value::Bool(b) => Some(Ok(f64::from(u8::from(*b)))),
        _ => None,
    };
    if let (Some(a), Some(b)) = (int(value), int(bound)) {
        if num_traits::Zero::is_zero(&b) {
            return Err(ModError::Raised(PyErrorValue {
                class: "ZeroDivisionError".into(),
                message: "integer modulo by zero".into(),
            }));
        }
        return Ok(!num_traits::Zero::is_zero(&(a % b)));
    }
    let (Some(a), Some(b)) = (float(value), float(bound)) else {
        return Err(ModError::Type);
    };
    let (a, b) = (a?, b?);
    if b == 0.0 {
        return Err(ModError::Raised(PyErrorValue {
            class: "ZeroDivisionError".into(),
            message: "float modulo by zero".into(),
        }));
    }
    // `fmod` and Python's `%` differ in sign only, so they are zero together; a NaN
    // result is true.
    let rest = a % b;
    Ok(rest != 0.0 || rest.is_nan())
}

/// One argument of printf-style formatting as its conversions see it.
enum FormatArg<'a> {
    Int(&'a Int),
    /// `True` or `False`: an int, whose `str` is its name.
    Bool,
    Float(f64),
    Str(&'a str),
    /// An object that is no number, str, tuple or mapping (`None`, a plain enum member, a
    /// set, a model): it has a `str` and a `repr` and no other conversion.
    Other(&'a Value),
}

/// `ModError` of an exception: a `TypeError` is [`ModError::Type`].
fn mod_raised(class: &str, message: impl Into<String>) -> ModError {
    if class == "TypeError" {
        return ModError::Type;
    }
    ModError::Raised(PyErrorValue {
        class: class.into(),
        message: message.into(),
    })
}

/// The next code of a format (`--fmtcnt >= 0`), `None` past its end.
fn next_code(codes: &[u32], pos: &mut usize) -> Option<u32> {
    let code = codes.get(*pos).copied()?;
    *pos += 1;
    Some(code)
}

/// The value of an ASCII digit.
fn ascii_digit(code: u32) -> Option<i64> {
    char::from_u32(code)
        .and_then(|c| c.to_digit(10))
        .map(i64::from)
}

/// Whether `format % arg` is not empty, for a str (`bytes` false: `PyUnicode_Format`, the
/// codes are code points) or bytes (`_PyBytes_FormatEx`) and one argument that is no tuple
/// and no mapping; or what the formatting raises.
///
/// A `%` takes `%`, or an optional `(key)` (`TypeError` "format requires a mapping"), flags
/// `-+ #0`, a width (digits or `*`), a precision (`.` and digits or `*`), one of `hlL` and
/// the conversion. Each `*` and each conversion takes the argument, the second time a
/// `TypeError` "not enough arguments for format string"; an argument left over is a
/// `TypeError` "not all arguments converted". The end of the format inside a conversion is
/// the `ValueError` "incomplete format".
///
/// # Errors
///
/// [`ModError::Type`] for a `TypeError`, else the `ValueError` or `OverflowError` Python
/// raises.
fn printf_truthy(codes: &[u32], bytes: bool, arg: &Value) -> Result<bool, ModError> {
    let arg = match arg {
        Value::Int(int) => FormatArg::Int(int),
        Value::Bool(_) => FormatArg::Bool,
        Value::Float(f) => FormatArg::Float(*f),
        Value::Str(text) => FormatArg::Str(text),
        // A tuple holds the arguments, a list, dict or bytes is a mapping to `%(key)s`
        // (`'1' % b'2'` is `'1'`), and an extension value may convert as a number.
        Value::Tuple(_) | Value::List(_) | Value::Dict(_) | Value::Bytes(_) | Value::Ext(_) => {
            return Err(ModError::Raised(crate::errors::not_ported(&format!(
                "printf-style formatting of a {} with a {} argument (`multiple_of`)",
                if bytes { "bytes" } else { "str" },
                arg.type_name()
            ))));
        }
        other => FormatArg::Other(other),
    };
    let is = |code: u32, c: char| code == u32::from(c);
    let incomplete = || mod_raised("ValueError", "incomplete format");
    let mut taken = false;
    let mut nonempty = false;
    let mut pos = 0;
    while pos < codes.len() {
        if !is(codes[pos], '%') {
            nonempty = true;
            pos += 1;
            continue;
        }
        pos += 1;
        match codes.get(pos) {
            Some(&code) if is(code, '%') => {
                nonempty = true;
                pos += 1;
                continue;
            }
            Some(&code) if is(code, '(') => return Err(ModError::Type),
            _ => {}
        }
        // Flags. The end of the format here leaves nothing else that raises.
        let mut code = loop {
            let Some(code) = next_code(codes, &mut pos) else {
                return Err(incomplete());
            };
            if !['-', '+', ' ', '#', '0']
                .into_iter()
                .any(|flag| is(code, flag))
            {
                break code;
            }
        };
        let mut ended = false;
        let mut width: i64 = -1;
        let mut prec: i64 = -1;
        if is(code, '*') {
            star_arg(&arg, &mut taken, i64::MAX, "ssize_t")?;
            match next_code(codes, &mut pos) {
                Some(next) => code = next,
                None => ended = true,
            }
        } else if let Some(digit) = ascii_digit(code) {
            width = digit;
            loop {
                let Some(next) = next_code(codes, &mut pos) else {
                    ended = true;
                    break;
                };
                code = next;
                let Some(digit) = ascii_digit(code) else {
                    break;
                };
                if width > (i64::MAX - digit) / 10 {
                    return Err(mod_raised("ValueError", "width too big"));
                }
                width = width * 10 + digit;
            }
        }
        if !ended && is(code, '.') {
            prec = 0;
            match next_code(codes, &mut pos) {
                None => ended = true,
                Some(next) if is(next, '*') => {
                    star_arg(&arg, &mut taken, i64::from(i32::MAX), "int")?;
                    match next_code(codes, &mut pos) {
                        Some(next) => code = next,
                        None => ended = true,
                    }
                }
                Some(next) => {
                    code = next;
                    if let Some(digit) = ascii_digit(code) {
                        prec = digit;
                        loop {
                            let Some(next) = next_code(codes, &mut pos) else {
                                ended = true;
                                break;
                            };
                            code = next;
                            let Some(digit) = ascii_digit(code) else {
                                break;
                            };
                            if prec > (i64::from(i32::MAX) - digit) / 10 {
                                let message = if bytes {
                                    "prec too big"
                                } else {
                                    "precision too big"
                                };
                                return Err(mod_raised("ValueError", message));
                            }
                            prec = prec * 10 + digit;
                        }
                    }
                }
            }
        }
        if !ended && ['h', 'l', 'L'].into_iter().any(|length| is(code, length)) {
            match next_code(codes, &mut pos) {
                Some(next) => code = next,
                None => ended = true,
            }
        }
        if ended {
            return Err(incomplete());
        }
        if std::mem::replace(&mut taken, true) {
            return Err(ModError::Type);
        }
        nonempty |= convert_arg(&arg, code, pos - 1, width, prec, bytes)?;
    }
    if !taken {
        return Err(ModError::Type);
    }
    Ok(nonempty)
}

/// A `*` width (`ssize_t`, up to `i64::MAX`) or precision (`int`): it takes the argument,
/// which must be an int (`TypeError` "* wants int") that fits (`OverflowError`).
fn star_arg(arg: &FormatArg<'_>, taken: &mut bool, max: i64, c_type: &str) -> Result<(), ModError> {
    if std::mem::replace(taken, true) {
        return Err(ModError::Type);
    }
    let fits = match arg {
        FormatArg::Int(int) => int.as_i64().is_some_and(|v| v >= -max - 1 && v <= max),
        FormatArg::Bool => true,
        _ => return Err(ModError::Type),
    };
    if fits {
        return Ok(());
    }
    Err(mod_raised(
        "OverflowError",
        format!("Python int too large to convert to C {c_type}"),
    ))
}

/// One conversion `code` (at `index`) of the argument: whether its text is not empty, or
/// what it raises.
fn convert_arg(
    arg: &FormatArg<'_>,
    code: u32,
    index: usize,
    width: i64,
    prec: i64,
    bytes: bool,
) -> Result<bool, ModError> {
    let Some(conversion) = char::from_u32(code) else {
        return Err(ModError::Type);
    };
    // A text of `str`, `repr` or `ascii`, cut to the precision and padded to the width.
    let text = |empty: bool| (!empty && prec != 0) || width > 0;
    let python_error = |error: PyErrorValue| mod_raised(&error.class, error.message);
    match conversion {
        's' | 'b' if bytes => Err(ModError::Type),
        's' | 'r' | 'a' => match arg {
            FormatArg::Int(int) => crate::value::int_digit_limit(int)
                .map(|()| text(false))
                .map_err(python_error),
            FormatArg::Str(value) if conversion == 's' => Ok(text(value.is_empty())),
            FormatArg::Other(value) if conversion == 's' => value
                .try_str()
                .map(|t| text(t.is_empty()))
                .map_err(python_error),
            FormatArg::Other(value) => value
                .try_repr()
                .map(|t| text(t.is_empty()))
                .map_err(python_error),
            FormatArg::Bool | FormatArg::Float(_) | FormatArg::Str(_) => Ok(text(false)),
        },
        'd' | 'i' | 'u' => match arg {
            FormatArg::Int(int) => crate::value::int_digit_limit(int)
                .map(|()| true)
                .map_err(python_error),
            FormatArg::Bool => Ok(true),
            FormatArg::Float(f) if f.is_nan() => Err(mod_raised(
                "ValueError",
                "cannot convert float NaN to integer",
            )),
            FormatArg::Float(f) if f.is_infinite() => Err(mod_raised(
                "OverflowError",
                "cannot convert float infinity to integer",
            )),
            FormatArg::Float(_) => Ok(true),
            FormatArg::Str(_) | FormatArg::Other(_) => Err(ModError::Type),
        },
        'o' | 'x' | 'X' => match arg {
            FormatArg::Int(_) | FormatArg::Bool => Ok(true),
            _ => Err(ModError::Type),
        },
        'e' | 'E' | 'f' | 'F' | 'g' | 'G' => match arg {
            FormatArg::Float(_) | FormatArg::Bool => Ok(true),
            FormatArg::Int(int) if int.to_f64().is_some_and(f64::is_finite) => Ok(true),
            // bytes: "float argument required, not int".
            FormatArg::Int(_) if bytes => Err(ModError::Type),
            FormatArg::Int(_) => Err(mod_raised(
                "OverflowError",
                "int too large to convert to float",
            )),
            FormatArg::Str(_) | FormatArg::Other(_) => Err(ModError::Type),
        },
        'c' => {
            let (max, range) = if bytes {
                (255, "256")
            } else {
                (0x10_FFFF, "0x110000")
            };
            match arg {
                FormatArg::Int(int) => match int.as_i64() {
                    Some(v) if (0..=max).contains(&v) => Ok(true),
                    _ => Err(mod_raised(
                        "OverflowError",
                        format!("%c arg not in range({range})"),
                    )),
                },
                FormatArg::Bool => Ok(true),
                FormatArg::Str(value) if !bytes && value.chars().count() == 1 => Ok(true),
                _ => Err(ModError::Type),
            }
        }
        // bytes writes a byte from 0x80 with `%c` of a negative `char`.
        _ if bytes && code >= 0x80 => Err(mod_raised(
            "OverflowError",
            "character argument not in range(0x110000)",
        )),
        _ => {
            let shown = if bytes || (31..=126).contains(&code) {
                conversion
            } else {
                '?'
            };
            Err(mod_raised(
                "ValueError",
                format!("unsupported format character '{shown}' (0x{code:x}) at index {index}"),
            ))
        }
    }
}

/// `PydanticUserError` with the link pydantic appends to its message
/// (`PydanticErrorMixin.__str__`).
fn user_error(code: &str, message: String) -> PyErrorValue {
    declaration_error(
        "PydanticUserError",
        format!(
            "{message}\n\nFor further information visit https://errors.pydantic.dev/2.14/u/{code}"
        ),
    )
}

/// Turns a union of models into a tagged union on `discriminator`
/// (`_discriminated_union.apply_discriminator` and `_ApplyInferenceDiscriminator`): the
/// choices of nested unions are taken in order, `None` makes it nullable, a schema that
/// is no union is a union of one choice, and every tag maps to one choice.
fn apply_discriminator(
    schema: CoreSchema,
    discriminator: &str,
) -> Result<CoreSchema, PyErrorValue> {
    let mut tagging = Tagging {
        discriminator,
        alias: None,
        choices: Vec::new(),
        nullable: false,
    };
    tagging.apply_to_root(schema, false)
}

/// The state of `_ApplyInferenceDiscriminator`.
struct Tagging<'a> {
    discriminator: &'a str,
    /// `_discriminator_alias`: the validation alias of the tag field, the same in every choice.
    alias: Option<String>,
    /// `_tagged_union_choices`, in the order the tags were found.
    choices: Vec<(Value, CoreSchema)>,
    /// `_should_be_nullable`.
    nullable: bool,
}

impl Tagging<'_> {
    /// `_apply_to_root`: a nullable schema stays the wrapper of the tagged union.
    fn apply_to_root(
        &mut self,
        schema: CoreSchema,
        is_nullable: bool,
    ) -> Result<CoreSchema, PyErrorValue> {
        let choices = match schema {
            CoreSchema::Nullable(inner) => {
                return Ok(CoreSchema::Nullable(Box::new(
                    self.apply_to_root(*inner, true)?,
                )));
            }
            CoreSchema::Union { choices, .. } => choices,
            other => vec![other],
        };
        let mut stack: Vec<CoreSchema> = choices.into_iter().rev().collect();
        while let Some(choice) = stack.pop() {
            self.handle_choice(choice, &mut stack)?;
        }
        let mut lookup = vec![self.discriminator.to_owned()];
        if let Some(alias) = &self.alias
            && alias != self.discriminator
        {
            lookup.push(alias.clone());
        }
        let tagged = CoreSchema::Tagged {
            discriminator: lookup,
            choices: std::mem::take(&mut self.choices),
        };
        Ok(if self.nullable && !is_nullable {
            CoreSchema::Nullable(Box::new(tagged))
        } else {
            tagged
        })
    }

    /// `_handle_choice`.
    fn handle_choice(
        &mut self,
        choice: CoreSchema,
        stack: &mut Vec<CoreSchema>,
    ) -> Result<(), PyErrorValue> {
        match choice {
            CoreSchema::None => self.nullable = true,
            CoreSchema::Nullable(inner) => {
                self.nullable = true;
                self.handle_choice(*inner, stack)?;
            }
            CoreSchema::Union { choices, .. } => stack.extend(choices.into_iter().rev()),
            CoreSchema::Tagged {
                discriminator,
                choices,
            } if discriminator.iter().any(|key| key == self.discriminator) => {
                // A tagged union on the same key: its choices join this one's.
                stack.extend(choices.into_iter().map(|(_, schema)| schema).rev());
            }
            CoreSchema::Model(_)
            | CoreSchema::Tagged { .. }
            | CoreSchema::LaxOrStrict { .. }
            | CoreSchema::Before { .. }
            | CoreSchema::After { .. }
            | CoreSchema::Wrap { .. } => {
                let tags = self.infer_tags(&choice)?;
                self.set_unique_choice(&choice, tags)?;
            }
            other => return Err(not_a_variant(&other)),
        }
        Ok(())
    }

    /// `_infer_discriminator_values_for_choice`.
    fn infer_tags(&mut self, choice: &CoreSchema) -> Result<Vec<Value>, PyErrorValue> {
        match choice {
            CoreSchema::Before { inner, .. }
            | CoreSchema::After { inner, .. }
            | CoreSchema::Wrap { inner, .. } => self.infer_tags(inner),
            CoreSchema::LaxOrStrict {
                lax, strict_schema, ..
            } => {
                let mut tags = self.infer_tags(lax)?;
                for tag in self.infer_tags(strict_schema)? {
                    if !tags.iter().any(|t| crate::value::py_eq(t, &tag)) {
                        tags.push(tag);
                    }
                }
                Ok(tags)
            }
            CoreSchema::Tagged { choices, .. } => {
                let mut tags = Vec::new();
                for (_, schema) in choices {
                    tags.extend(self.infer_tags(schema)?);
                }
                Ok(tags)
            }
            CoreSchema::Union { choices, .. } => {
                let mut tags = Vec::new();
                for schema in choices {
                    tags.extend(self.infer_tags(schema)?);
                }
                Ok(tags)
            }
            CoreSchema::Nullable(inner) => {
                self.nullable = true;
                self.infer_tags(inner)
            }
            CoreSchema::Model(class) => {
                let source = format!("Model {}", Value::from(class.name.as_str()).repr());
                if class.root {
                    return match class.fields.first() {
                        Some(root) => self.infer_tags(&root.schema),
                        None => Err(not_a_variant(choice)),
                    };
                }
                let Some(field) = class.field(self.discriminator) else {
                    return Err(user_error(
                        "discriminator-no-field",
                        format!(
                            "{source} needs a discriminator field for key {}",
                            Value::from(self.discriminator).repr()
                        ),
                    ));
                };
                self.field_tags(field, &source)
            }
            other => Err(not_a_variant(other)),
        }
    }

    /// `_infer_discriminator_values_for_field`: the alias of the tag field, then its tags.
    fn field_tags(&mut self, field: &ModelField, source: &str) -> Result<Vec<Value>, PyErrorValue> {
        // The core schema holds a str, or the lists of a path or of the paths of choices.
        let alias = match field.field.effective_validation_alias() {
            None => self.discriminator.to_owned(),
            Some(ValidationAlias::Name(name)) => name,
            Some(other) => {
                let lists = match &other {
                    ValidationAlias::Path(path) => path.list_repr(),
                    _ => format!(
                        "[{}]",
                        other
                            .paths()
                            .iter()
                            .map(AliasPath::list_repr)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                return Err(user_error(
                    "discriminator-alias-type",
                    format!("Alias {lists} is not supported in a discriminated union"),
                ));
            }
        };
        match &self.alias {
            None => self.alias = Some(alias),
            Some(known) if *known != alias => {
                return Err(user_error(
                    "discriminator-alias",
                    format!(
                        "Aliases for discriminator {} must be the same (got {alias}, {known})",
                        Value::from(self.discriminator).repr()
                    ),
                ));
            }
            Some(_) => {}
        }
        self.inner_tags(&field.schema, source)
    }

    /// `_infer_discriminator_values_for_inner_schema`.
    fn inner_tags(&self, schema: &CoreSchema, source: &str) -> Result<Vec<Value>, PyErrorValue> {
        match schema {
            CoreSchema::Literal(tags) => Ok(tags.clone()),
            CoreSchema::None => Ok(vec![Value::None]),
            CoreSchema::Union { choices, .. } => {
                let mut tags = Vec::new();
                for choice in choices {
                    tags.extend(self.inner_tags(choice, source)?);
                }
                Ok(tags)
            }
            CoreSchema::After { inner, .. } => self.inner_tags(inner, source),
            CoreSchema::Model(class) if class.root => match class.fields.first() {
                Some(root) => self.inner_tags(&root.schema, source),
                None => Err(self.needs_literal(source)),
            },
            CoreSchema::Before { .. } | CoreSchema::Wrap { .. } | CoreSchema::Plain { .. } => {
                let mode = match schema {
                    CoreSchema::Before { .. } => "before",
                    CoreSchema::Wrap { .. } => "wrap",
                    _ => "plain",
                };
                Err(user_error(
                    "discriminator-validator",
                    format!(
                        "Cannot use a mode={} validator in the discriminator field {} of {source}",
                        Value::from(mode).repr(),
                        Value::from(self.discriminator).repr()
                    ),
                ))
            }
            _ => Err(self.needs_literal(source)),
        }
    }

    fn needs_literal(&self, source: &str) -> PyErrorValue {
        user_error(
            "discriminator-needs-literal",
            format!(
                "{source} needs field {} to be of type `Literal`",
                Value::from(self.discriminator).repr()
            ),
        )
    }

    /// `_set_unique_choice_for_values`: a tag that maps to another choice is a `TypeError`.
    fn set_unique_choice(
        &mut self,
        choice: &CoreSchema,
        tags: Vec<Value>,
    ) -> Result<(), PyErrorValue> {
        for tag in tags {
            match self
                .choices
                .iter()
                .find(|(known, _)| crate::value::py_eq(known, &tag))
            {
                Some((_, existing)) if !same_choice(existing, choice) => {
                    return Err(declaration_error(
                        "TypeError",
                        format!(
                            "Value {} for discriminator {} mapped to multiple choices",
                            tag.repr(),
                            Value::from(self.discriminator).repr()
                        ),
                    ));
                }
                Some(_) => {}
                None => self.choices.push((tag, choice.clone())),
            }
        }
        Ok(())
    }
}

/// Whether two choices of a tagged union are equal (`existing_choice != choice` compares
/// the core schemas): equal schemas, functions and classes by identity, not by name.
fn same_choice(a: &CoreSchema, b: &CoreSchema) -> bool {
    crate::validate::same_schema(a, b)
}

/// The `TypeError` of a choice that cannot be discriminated, named by its schema type.
fn not_a_variant(choice: &CoreSchema) -> PyErrorValue {
    let mut message = format!(
        "The core schema type {} is not a valid discriminated union variant.",
        Value::Str(choice.schema_type()).repr()
    );
    if matches!(choice, CoreSchema::List { .. }) {
        message.push_str(
            " If you are making use of a list of union types, make sure the discriminator \
             is applied to the union type and not the list (e.g. \
             `list[Annotated[<T> | <U>, Field(discriminator=...)]]`).",
        );
    }
    declaration_error("TypeError", message)
}
