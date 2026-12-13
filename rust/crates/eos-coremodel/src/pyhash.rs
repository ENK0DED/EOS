//! `hash(tuple)` of CPython 3.13 over the hashes of its items, for the tuples whose items
//! `eos_pydantic::value::py_hash` does not hash: those holding a `PydanticBaseModel`, whose
//! hash is that of its `_uuid` (`PydanticBaseModel.__hash__`).
//!
//! WAITING (eos-pydantic): `eos-pydantic` combines the hashes of a tuple's items in a
//! private function; with a public `tuple_hash` over item hashes (or a `py_hash` that asks
//! for the hash of a model) this module goes. `hash(str)` and every other hash come from
//! `eos-pydantic` (`py_hash`, `str_hash`).

/// `hash(tuple)` of CPython 3.13 (`tuplehash` of `Objects/tupleobject.c`, the xxHash
/// scheme) over the hashes of the items.
#[must_use]
pub fn tuple_hash(lanes: &[i64]) -> i64 {
    const PRIME_1: u64 = 11_400_714_785_074_694_791;
    const PRIME_2: u64 = 14_029_467_366_897_019_727;
    const PRIME_5: u64 = 2_870_177_450_012_600_261;
    let mut acc = PRIME_5;
    for &lane in lanes {
        acc = acc.wrapping_add(lane.cast_unsigned().wrapping_mul(PRIME_2));
        acc = acc.rotate_left(31);
        acc = acc.wrapping_mul(PRIME_1);
    }
    acc = acc.wrapping_add((lanes.len() as u64) ^ (PRIME_5 ^ 3_527_539));
    if acc == u64::MAX {
        return 1_546_275_796;
    }
    acc.cast_signed()
}

#[cfg(test)]
mod tests {
    use eos_pydantic::value::{Value, py_hash};

    use super::tuple_hash;

    #[test]
    fn combines_as_the_hash_of_eos_pydantic() {
        // A tuple whose items both hash: the two combinations agree.
        let items = vec![
            Value::Str("a".to_owned()),
            Value::from(1),
            Value::Tuple(vec![Value::Float(2.5), Value::None]),
        ];
        let lanes: Vec<i64> = items.iter().filter_map(py_hash).collect();
        assert_eq!(lanes.len(), 3);
        assert_eq!(Some(tuple_hash(&lanes)), py_hash(&Value::Tuple(items)));
        assert_eq!(Some(tuple_hash(&[])), py_hash(&Value::Tuple(Vec::new())));
    }
}
