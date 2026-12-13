//! The names of the index fields, which the recorder cannot replay.
//!
//! A name the index class lacks raises `AttributeError` in Python
//! (`pd.DatetimeIndex([]).bogus`), which the recorder takes for a mistake of the
//! target and does not record. The port checks the name before it looks at the values,
//! so an empty index and one of `NaT` only raise as a full one does. The fields
//! themselves are in `pandasindex/index_method` ("field ...").

use eos_pandas_time::index::{
    DATETIME_BOOL_FIELDS, DATETIME_INT_FIELDS, DatetimeIndex, TIMEDELTA_FIELDS, TimedeltaIndex,
};
use eos_pandas_time::unit::{NAT, Reso};

fn datetimes() -> Vec<DatetimeIndex> {
    vec![
        DatetimeIndex::new(vec![], Reso::Ns, None),
        DatetimeIndex::new(vec![NAT], Reso::S, None),
        DatetimeIndex::new(vec![1, 2], Reso::S, None),
    ]
}

fn timedeltas() -> Vec<TimedeltaIndex> {
    vec![
        TimedeltaIndex::new(vec![], Reso::Ns),
        TimedeltaIndex::new(vec![NAT], Reso::S),
        TimedeltaIndex::new(vec![1, 2], Reso::S),
    ]
}

#[test]
fn a_name_the_datetime_index_lacks_raises_whatever_the_values() {
    for index in datetimes() {
        for name in ["bogus", "days", "week", "weekofyear"] {
            for err in [index.field(name).err(), index.bool_field(name).err()] {
                let err = err.map(|e| (e.class, e.message));
                assert_eq!(
                    err,
                    Some((
                        "AttributeError",
                        format!("'DatetimeIndex' object has no attribute '{name}'")
                    )),
                    "{name} of {} values",
                    index.len()
                );
            }
        }
        // pandas has these: `date` is `DatetimeIndex::date`, the others are refused.
        for (name, class) in [
            ("date", "ValueError"),
            ("daysinmonth", "NotImplementedError"),
            ("time", "NotImplementedError"),
            ("timetz", "NotImplementedError"),
        ] {
            for err in [index.field(name).err(), index.bool_field(name).err()] {
                assert_eq!(err.map(|e| e.class), Some(class), "{name}");
            }
        }
        for name in DATETIME_INT_FIELDS {
            assert!(index.field(name).is_ok(), "{name}");
            assert_eq!(
                index.bool_field(name).err().map(|e| e.class),
                Some("ValueError")
            );
        }
        for name in DATETIME_BOOL_FIELDS {
            assert!(index.bool_field(name).is_ok(), "{name}");
            assert_eq!(index.field(name).err().map(|e| e.class), Some("ValueError"));
        }
    }
}

#[test]
fn a_name_the_timedelta_index_lacks_raises_whatever_the_values() {
    for index in timedeltas() {
        for name in ["bogus", "quarter", "year"] {
            let err = index.field(name).err().map(|e| (e.class, e.message));
            assert_eq!(
                err,
                Some((
                    "AttributeError",
                    format!("'TimedeltaIndex' object has no attribute '{name}'")
                )),
                "{name} of {} values",
                index.len()
            );
        }
        for name in TIMEDELTA_FIELDS {
            assert!(index.field(name).is_ok(), "{name}");
        }
    }
}

#[test]
fn the_components_of_a_timedelta_index_are_not_ported() {
    // pandas gives a `DataFrame` of the fields of `Timedelta.components`.
    for index in timedeltas() {
        let err = index
            .field("components")
            .err()
            .map(|e| (e.class, e.message));
        assert_eq!(
            err,
            Some((
                "NotImplementedError",
                "TimedeltaIndex.components is not ported".to_owned()
            )),
            "{} values",
            index.len()
        );
    }
}
