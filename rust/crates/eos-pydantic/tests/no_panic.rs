//! States that no Python call produces, which the crate reads without a panic.

use eos_pydantic::errors::truncate;
use eos_pydantic::value::{EnumClass, EnumKind, EnumMember, Value};

#[test]
fn a_member_with_an_index_beyond_its_class_reads_as_empty() {
    let class = EnumClass::new("Color", EnumKind::Plain, vec![("RED", Value::from(1))]);
    let member = EnumMember { class, index: 5 };
    assert_eq!(member.name(), "");
    assert!(matches!(member.value(), Value::None));
}

#[test]
fn truncation_to_no_bytes_keeps_the_ellipsis() {
    assert_eq!(truncate("abc", 0), "...");
}
