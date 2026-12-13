//! Bounds that pydantic converts through their numeric protocol or formats as a mapping:
//! every path raises the one `NotPortedError`, none a `TypeError` that reads like Python's.
//! An extension value as an input (not a bound) raises "Unable to apply constraint". What
//! Python returns for the same inputs is stated in `PORTING.md`.

use std::any::Any;
use std::sync::Arc;

use eos_pydantic::errors::{ErrorKind, NOT_PORTED};
use eos_pydantic::model::{self, Error};
use eos_pydantic::schema::{
    AliasPath, Field, MAX_ALIAS_PATH_ITEMS, Meta, ModelBuilder, PathItem, Type, ValidationAlias,
};
use eos_pydantic::value::{Dict, ExtObject, ExtValue, PyErrorValue, Value};

/// A stand-in of `Decimal('2')`: an extension value whose numeric protocol the port has not.
#[derive(Debug)]
struct Decimal;

impl ExtObject for Decimal {
    fn type_name(&self) -> &str {
        "Decimal"
    }

    fn repr(&self) -> String {
        "Decimal('2')".to_owned()
    }

    fn str(&self) -> String {
        "2".to_owned()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().is::<Self>()
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "Decimal"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn decimal() -> Value {
    Value::Ext(ExtValue(Arc::new(Decimal)))
}

fn assert_not_ported(error: &PyErrorValue, what: &str) {
    assert_eq!(error.class, NOT_PORTED, "{what}: {}", error.message);
    assert!(
        error.message.starts_with("not ported: "),
        "{what}: {}",
        error.message
    );
}

fn declared(annotation: Type, field: Field) -> Result<(), PyErrorValue> {
    ModelBuilder::new("M")
        .field("x", annotation, field)
        .try_build()
        .map(|_| ())
}

#[test]
fn an_extension_bound_is_refused_at_declaration_on_every_type() {
    let cases: Vec<(&str, Type, Field)> = vec![
        (
            "int multiple_of",
            Type::Int,
            Field::required().multiple_of(decimal()),
        ),
        (
            "float multiple_of",
            Type::Float,
            Field::required().multiple_of(decimal()),
        ),
        ("float gt", Type::Float, Field::required().gt(decimal())),
        (
            "Any multiple_of",
            Type::Any,
            Field::required().multiple_of(decimal()),
        ),
        ("Any gt", Type::Any, Field::required().gt(decimal())),
        (
            "list[Annotated[int, Ge(Decimal)]]",
            Type::list(Type::Annotated(
                Box::new(Type::Int),
                vec![Meta::Ge(decimal())],
            )),
            Field::required(),
        ),
    ];
    for (what, annotation, field) in cases {
        match declared(annotation, field) {
            Err(error) => assert_not_ported(&error, what),
            Ok(()) => panic!("{what}: declared"),
        }
    }
}

#[test]
fn an_extension_context_of_a_known_error_is_not_ported() {
    match ErrorKind::known_number("greater_than", "gt", decimal()) {
        Err(error) => assert_not_ported(&error, "known_number"),
        Ok(_) => panic!("known_number took a Decimal"),
    }
    // A value that is no `Number` keeps Python's own `TypeError`.
    let error = ErrorKind::known_number("greater_than", "gt", Value::None).err();
    assert_eq!(error.map(|error| error.class), Some("TypeError".to_owned()));
}

#[test]
fn a_str_formatted_with_a_tuple_or_a_mapping_is_not_ported() {
    for (what, bound) in [
        ("bytes", Value::Bytes(b"2".to_vec())),
        ("tuple", Value::Tuple(vec![Value::from(2)])),
        ("list", Value::List(vec![Value::from(2)])),
        ("dict", Value::Dict(Dict::new())),
    ] {
        let class = ModelBuilder::new("S")
            .field("x", Type::Str, Field::required().multiple_of(bound))
            .try_build()
            .unwrap_or_else(|error| panic!("{what}: {}", error.message));
        for input in ["1", "%s"] {
            let data = Value::Dict(Dict::from_str_pairs(vec![(
                "x".to_owned(),
                Value::from(input),
            )]));
            match model::model_validate(&class, &data, None) {
                Err(Error::Raised(error)) => assert_not_ported(&error, what),
                Err(Error::Validation(error)) => panic!("{what} {input}: {error:?}"),
                Ok(value) => panic!("{what} {input}: {}", value.repr()),
            }
        }
    }
}

#[test]
fn an_extension_input_of_any_with_a_number_bound_is_unable_to_apply() {
    let class = ModelBuilder::new("A")
        .field("x", Type::Any, Field::required().gt(1))
        .try_build()
        .unwrap_or_else(|error| panic!("{}", error.message));
    let data = Value::Dict(Dict::from_str_pairs(vec![("x".to_owned(), decimal())]));
    match model::model_validate(&class, &data, None) {
        Err(Error::Raised(error)) => {
            assert_eq!(error.class, "TypeError");
            assert_eq!(
                error.message,
                "Unable to apply constraint 'gt' to supplied value 2"
            );
        }
        Err(Error::Validation(error)) => panic!("{error:?}"),
        Ok(value) => panic!("{}", value.repr()),
    }
}

#[test]
fn an_alias_path_of_more_than_a_thousand_items_is_not_ported() {
    let path = |items: usize| {
        Field::required().validation_alias_form(ValidationAlias::Path(AliasPath::new(
            "x",
            vec![PathItem::Index(0); items - 1],
        )))
    };
    assert_eq!(MAX_ALIAS_PATH_ITEMS, 1_000);
    assert!(declared(Type::Int, path(MAX_ALIAS_PATH_ITEMS)).is_ok());
    match declared(Type::Int, path(MAX_ALIAS_PATH_ITEMS + 1)) {
        Err(error) => assert_not_ported(&error, "AliasPath"),
        Ok(()) => panic!("an AliasPath of 1,001 items declared"),
    }
}
