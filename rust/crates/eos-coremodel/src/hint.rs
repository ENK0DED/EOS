//! The type hints the nested-value mixin walks, as Python holds them.
//!
//! `PydanticModelNestedValueMixin._get_key_types` walks `model_fields[key].annotation`
//! with `typing.get_origin` and `get_args`, and `_initialize_value` and the type checks of
//! `_set_nested_value` look at the objects it returns: classes, `typing.Any`, generic
//! aliases, `X | None`, `Literal[...]`, `Annotated[...]`. Their `repr` is part of the
//! messages. The annotation of `eos-pydantic` ([`Type`]) says what pydantic validates, not
//! how Python spells it: `Optional[X]` and `X | None`, `list[X]` and `typing.List[X]`, a
//! bare `list` and `list[Any]` are one [`Type`] each but different objects to the mixin.
//! [`Hint`] is the Python object; [`from_type`] reads the common spelling from a [`Type`],
//! and [`register_model`] records the hints of the fields whose spelling differs (see
//! `rust/PORTING.md`) and [`register_enum`] the module of an enum class. A model class
//! states its module itself (`ModelClass::module`).
//!
//! The registry is global, as Python's classes are: it holds weak references to the
//! classes, so a class that is dropped leaves the registry.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use eos_pydantic::schema::{ExtType, ModelClass, Type};
use eos_pydantic::value::{EnumClass, EnumKind, Value};

use crate::error::{PyError, PyResult};

/// A builtin class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    /// `type(None)`.
    NoneType,
    /// `bool`.
    Bool,
    /// `int`.
    Int,
    /// `float`.
    Float,
    /// `str`.
    Str,
    /// `bytes`.
    Bytes,
    /// `list`.
    List,
    /// `dict`.
    Dict,
    /// `tuple`.
    Tuple,
    /// `set`.
    Set,
    /// `frozenset`.
    FrozenSet,
}

impl Builtin {
    /// `__name__`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NoneType => "NoneType",
            Self::Bool => "bool",
            Self::Int => "int",
            Self::Float => "float",
            Self::Str => "str",
            Self::Bytes => "bytes",
            Self::List => "list",
            Self::Dict => "dict",
            Self::Tuple => "tuple",
            Self::Set => "set",
            Self::FrozenSet => "frozenset",
        }
    }

    /// The name of the alias of `typing` (`List`), for [`Hint::Generic`] with `typing`.
    fn typing_name(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Dict => "Dict",
            Self::Tuple => "Tuple",
            Self::Set => "Set",
            Self::FrozenSet => "FrozenSet",
            other => other.name(),
        }
    }
}

/// A class a hint names.
#[derive(Clone)]
pub enum ClassRef {
    /// A builtin class.
    Builtin(Builtin),
    /// A model class.
    Model(Arc<ModelClass>),
    /// An enum class.
    Enum(Arc<EnumClass>),
    /// A class of another crate (`pathlib.Path`, `uuid.UUID`).
    Ext(Arc<dyn ExtType>),
}

/// A type hint as Python holds it.
#[derive(Clone)]
pub enum Hint {
    /// A class (`int`, `Address`, `Color`, the bare `list`).
    Class(ClassRef),
    /// `typing.Any`, a class in Python 3.13 that refuses instances and `isinstance`.
    Any,
    /// `typing.Union[...]` and `typing.Optional[...]` (`NoneType` among the members).
    Union(Vec<Hint>),
    /// `X | Y` (`types.UnionType`), which `_get_key_types` keeps whole.
    Pep604(Vec<Hint>),
    /// `list[X]`, `dict[K, V]`, `tuple[...]`, `set[X]`; `typing` for `typing.List[X]` and
    /// the other aliases of `typing`.
    Generic {
        /// `get_origin(hint)`.
        origin: Builtin,
        /// `get_args(hint)`.
        args: Vec<Hint>,
        /// Spelled with the alias of `typing`.
        typing: bool,
    },
    /// `typing.Literal[...]`.
    Literal(Vec<Value>),
    /// `typing.Annotated[X, ...]` below the top level (pydantic strips the top level), with
    /// the `repr` of its metadata.
    Annotated(Box<Hint>, String),
    /// `...` in `tuple[X, ...]`.
    Ellipsis,
    /// A type variable a generic class leaves open (`T`): no class, and `get_origin` of it
    /// is `None`. `_get_key_types` takes it as its bound (`__bound__`), or as `Any`.
    TypeVar {
        /// `__name__`.
        name: String,
        /// `__bound__`.
        bound: Option<Box<Hint>>,
    },
}

/// The hints of fields of a model class whose Python spelling [`from_type`] does not read
/// from their [`Type`].
#[derive(Clone, Default)]
pub struct ClassInfo {
    /// `(field, hint)`: the annotation of the field as pydantic holds it.
    pub hints: Vec<(String, Hint)>,
    /// The class has `PydanticModelNestedValueMixin` among its bases without being a
    /// `PydanticBaseModel` (`SettingsEOS`): its instances have the methods of the mixin.
    pub mixin: bool,
}

type ModelEntry = (Weak<ModelClass>, ClassInfo);
type EnumEntry = (Weak<EnumClass>, String);

static MODELS: Mutex<Vec<ModelEntry>> = Mutex::new(Vec::new());
static ENUMS: Mutex<Vec<EnumEntry>> = Mutex::new(Vec::new());

/// The module of an enum class that is not registered: a class of the main script.
const UNREGISTERED_MODULE: &str = "__main__";

/// Records the hints of fields that [`from_type`] does not spell as Python does
/// (`X | None`, `typing.List[X]`), and whether the class has the mixin.
///
/// WAITING (eos-pydantic): `Type` has one form for `X | None` and `Optional[X]`, and one
/// for `typing.List[X]` and `list[X]`.
pub fn register_model(class: &Arc<ModelClass>, info: ClassInfo) {
    let mut models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    models.retain(|(weak, _)| {
        weak.strong_count() > 0 && !std::ptr::eq(weak.as_ptr(), Arc::as_ptr(class))
    });
    models.push((Arc::downgrade(class), info));
}

/// Records the module of an enum class.
///
/// WAITING (eos-pydantic): `EnumClass` has no `__module__`, which the `repr` of a hint
/// that names the class writes (`typing.Optional[module.Color]`).
pub fn register_enum(class: &Arc<EnumClass>, module: &str) {
    let mut enums = ENUMS.lock().unwrap_or_else(PoisonError::into_inner);
    enums.retain(|(weak, _)| {
        weak.strong_count() > 0 && !std::ptr::eq(weak.as_ptr(), Arc::as_ptr(class))
    });
    enums.push((Arc::downgrade(class), module.to_owned()));
}

fn model_info(class: &ModelClass) -> Option<ClassInfo> {
    let models = MODELS.lock().unwrap_or_else(PoisonError::into_inner);
    models
        .iter()
        .find(|(weak, _)| weak.strong_count() > 0 && std::ptr::eq(weak.as_ptr(), class))
        .map(|(_, info)| info.clone())
}

/// Whether a model class is registered with [`ClassInfo::mixin`].
#[must_use]
pub fn is_mixin(class: &ModelClass) -> bool {
    model_info(class).is_some_and(|info| info.mixin)
}

/// `__module__` of an enum class.
#[must_use]
pub fn enum_module(class: &EnumClass) -> String {
    let enums = ENUMS.lock().unwrap_or_else(PoisonError::into_inner);
    enums
        .iter()
        .find(|(weak, _)| weak.strong_count() > 0 && std::ptr::eq(weak.as_ptr(), class))
        .map_or_else(
            || UNREGISTERED_MODULE.to_owned(),
            |(_, module)| module.clone(),
        )
}

/// `model_fields[name].annotation`: the registered hint, or that of [`from_type`].
#[must_use]
pub fn field_hint(class: &ModelClass, name: &str) -> Option<Hint> {
    let field = class.field(name)?;
    if let Some(info) = model_info(class)
        && let Some((_, hint)) = info.hints.iter().find(|(field, _)| field == name)
    {
        return Some(hint.clone());
    }
    Some(from_type(&field.annotation, true))
}

/// The hint Python holds for an annotation in its common spelling: `Optional[X]`,
/// `list[X]`, `dict[K, V]`; at the top level (`top`) without `Annotated`, which pydantic
/// moves into the `FieldInfo`. The metadata of a nested `Annotated` is written as
/// `eos-pydantic` names it, which is not always Python's `repr`.
#[must_use]
pub fn from_type(annotation: &Type, top: bool) -> Hint {
    let nested = |t: &Type| from_type(t, false);
    match annotation {
        Type::Any => Hint::Any,
        Type::None => Hint::Class(ClassRef::Builtin(Builtin::NoneType)),
        Type::Bool => Hint::Class(ClassRef::Builtin(Builtin::Bool)),
        Type::StrictBool if top => Hint::Class(ClassRef::Builtin(Builtin::Bool)),
        Type::StrictBool => Hint::Annotated(
            Box::new(Hint::Class(ClassRef::Builtin(Builtin::Bool))),
            "Strict(strict=True)".to_owned(),
        ),
        Type::Int => Hint::Class(ClassRef::Builtin(Builtin::Int)),
        Type::Float => Hint::Class(ClassRef::Builtin(Builtin::Float)),
        Type::Str => Hint::Class(ClassRef::Builtin(Builtin::Str)),
        Type::Bytes => Hint::Class(ClassRef::Builtin(Builtin::Bytes)),
        Type::Literal(values) => Hint::Literal(values.clone()),
        Type::Enum(class) => Hint::Class(ClassRef::Enum(Arc::clone(class))),
        Type::Optional(inner) => Hint::Union(vec![
            nested(inner),
            Hint::Class(ClassRef::Builtin(Builtin::NoneType)),
        ]),
        Type::Union(members) => Hint::Union(members.iter().map(nested).collect()),
        Type::List(inner) => generic(Builtin::List, vec![nested(inner)]),
        Type::Tuple(items) => generic(Builtin::Tuple, items.iter().map(nested).collect()),
        Type::TupleOf(inner) => generic(Builtin::Tuple, vec![nested(inner), Hint::Ellipsis]),
        Type::Set(inner) => generic(Builtin::Set, vec![nested(inner)]),
        Type::FrozenSet(inner) => generic(Builtin::FrozenSet, vec![nested(inner)]),
        Type::Bare(form) => Hint::Class(ClassRef::Builtin(match form.as_ref() {
            Type::Dict(..) => Builtin::Dict,
            Type::Set(_) => Builtin::Set,
            Type::FrozenSet(_) => Builtin::FrozenSet,
            Type::TupleOf(_) | Type::Tuple(_) => Builtin::Tuple,
            _ => Builtin::List,
        })),
        Type::TypeVar(variable) => Hint::TypeVar {
            name: variable.name.clone(),
            bound: variable.bound.as_ref().map(|bound| Box::new(nested(bound))),
        },
        Type::Dict(key, value) => generic(Builtin::Dict, vec![nested(key), nested(value)]),
        Type::Model(class) => Hint::Class(ClassRef::Model(Arc::clone(class))),
        Type::Annotated(inner, _) if top => from_type(inner, true),
        Type::Annotated(inner, metadata) => Hint::Annotated(
            Box::new(nested(inner)),
            metadata
                .iter()
                .map(eos_pydantic::schema::Meta::text)
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Type::Ext(ext) => Hint::Class(ClassRef::Ext(Arc::clone(ext))),
    }
}

/// `list[X]` and the other generic aliases of the builtins.
#[must_use]
pub fn generic(origin: Builtin, args: Vec<Hint>) -> Hint {
    Hint::Generic {
        origin,
        args,
        typing: false,
    }
}

/// `typing.List[X]` and the other aliases of `typing`.
#[must_use]
pub fn typing_generic(origin: Builtin, args: Vec<Hint>) -> Hint {
    Hint::Generic {
        origin,
        args,
        typing: true,
    }
}

/// `type(None)`.
#[must_use]
pub fn none_type() -> Hint {
    Hint::Class(ClassRef::Builtin(Builtin::NoneType))
}

impl Hint {
    /// Returns whether the hint is `type(None)`.
    #[must_use]
    pub fn is_none_type(&self) -> bool {
        matches!(self, Self::Class(ClassRef::Builtin(Builtin::NoneType)))
    }

    /// `isinstance(hint, type)`: a class, `typing.Any` included.
    #[must_use]
    pub fn is_class(&self) -> bool {
        matches!(self, Self::Class(_) | Self::Any)
    }

    /// `repr(hint)` (and `str(hint)`, which is the same for every hint here).
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            Self::Class(ClassRef::Builtin(builtin)) => format!("<class '{}'>", builtin.name()),
            Self::Class(ClassRef::Model(class)) => class.repr(),
            Self::Class(ClassRef::Enum(class)) => format!("<enum '{}'>", class.name),
            Self::Class(ClassRef::Ext(ext)) => ext.class_repr(),
            other => other.arg_repr(),
        }
    }

    /// The `repr` of the hint as an argument of another (`typing._type_repr`): a class by
    /// its qualified name.
    fn arg_repr(&self) -> String {
        let join = |args: &[Self]| {
            args.iter()
                .map(Self::arg_repr)
                .collect::<Vec<_>>()
                .join(", ")
        };
        match self {
            Self::Class(ClassRef::Builtin(builtin)) => builtin.name().to_owned(),
            Self::Class(ClassRef::Model(class)) => format!(
                "{}.{}",
                class.module.as_deref().unwrap_or(UNREGISTERED_MODULE),
                class.qualified_name()
            ),
            Self::Class(ClassRef::Enum(class)) => format!("{}.{}", enum_module(class), class.name),
            // `module.Qualname`, as the class `repr` writes it inside `<class '...'>`.
            Self::Class(ClassRef::Ext(ext)) => {
                let repr = ext.class_repr();
                repr.strip_prefix("<class '")
                    .and_then(|inner| inner.strip_suffix("'>"))
                    .map_or_else(|| ext.name().to_owned(), str::to_owned)
            }
            Self::Any => "typing.Any".to_owned(),
            Self::Union(members) => {
                if members.len() == 2 {
                    if members[0].is_none_type() {
                        return format!("typing.Optional[{}]", members[1].arg_repr());
                    }
                    if members[1].is_none_type() {
                        return format!("typing.Optional[{}]", members[0].arg_repr());
                    }
                }
                format!("typing.Union[{}]", join(members))
            }
            Self::Pep604(members) => members
                .iter()
                .map(|member| {
                    if member.is_none_type() {
                        "None".to_owned()
                    } else {
                        member.arg_repr()
                    }
                })
                .collect::<Vec<_>>()
                .join(" | "),
            Self::Generic {
                origin,
                args,
                typing,
            } => {
                let name = if *typing {
                    format!("typing.{}", origin.typing_name())
                } else {
                    origin.name().to_owned()
                };
                if args.is_empty() {
                    if *origin == Builtin::Tuple && !*typing {
                        return format!("{name}[()]");
                    }
                    return name;
                }
                format!("{name}[{}]", join(args))
            }
            Self::Literal(values) => format!(
                "typing.Literal[{}]",
                values
                    .iter()
                    .map(Value::repr)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Annotated(inner, metadata) => {
                format!("typing.Annotated[{}, {metadata}]", inner.arg_repr())
            }
            Self::Ellipsis => "...".to_owned(),
            Self::TypeVar { name, .. } => format!("~{name}"),
        }
    }

    /// `isinstance(value, hint)` for a hint that [`is_class`](Self::is_class).
    ///
    /// # Errors
    ///
    /// `TypeError` for `typing.Any`; `Unported` for a class of another crate.
    pub fn is_instance(&self, value: &Value) -> PyResult<bool> {
        let class = match self {
            Self::Any => {
                return Err(PyError::type_error(
                    "typing.Any cannot be used with isinstance()",
                ));
            }
            Self::Class(class) => class,
            _ => return Ok(false),
        };
        Ok(match class {
            ClassRef::Builtin(builtin) => builtin_instance(*builtin, value),
            ClassRef::Model(class) => {
                matches!(value, Value::Model(model) if model.class.inherits(class))
            }
            ClassRef::Enum(class) => {
                matches!(value, Value::Enum(member) if Arc::ptr_eq(&member.class, class))
            }
            ClassRef::Ext(class) => match value {
                Value::Ext(ext) => ext.0.is_instance_of(class.name()),
                _ => false,
            },
        })
    }
}

/// `isinstance(value, builtin)`: `bool` is an `int`, a str enum a `str`, an int enum an
/// `int`.
fn builtin_instance(builtin: Builtin, value: &Value) -> bool {
    let kind = match value {
        Value::Enum(member) => Some(member.class.kind),
        _ => None,
    };
    match builtin {
        Builtin::NoneType => matches!(value, Value::None),
        Builtin::Bool => matches!(value, Value::Bool(_)),
        Builtin::Int => {
            matches!(value, Value::Int(_) | Value::Bool(_)) || kind.is_some_and(EnumKind::is_int)
        }
        Builtin::Float => matches!(value, Value::Float(_)),
        Builtin::Str => matches!(value, Value::Str(_)) || kind.is_some_and(EnumKind::is_str),
        Builtin::Bytes => matches!(value, Value::Bytes(_)),
        Builtin::List => matches!(value, Value::List(_)),
        Builtin::Dict => matches!(value, Value::Dict(_)),
        Builtin::Tuple => matches!(value, Value::Tuple(_)),
        Builtin::Set => matches!(value, Value::Set(_)),
        Builtin::FrozenSet => matches!(value, Value::FrozenSet(_)),
    }
}
