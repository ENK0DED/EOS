//! A date-time whose zone is `pydantic_core.TzInfo` (`Tz::Core`, a fixed offset) is
//! written as a fixed zone and read back equal: same instant, same offset.

use eos_database::pickle::{self, convert};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::tz::core_tz;

#[test]
fn a_datetime_with_a_pydantic_core_zone_reads_back_equal() {
    for class in [DtClass::Pydantic, DtClass::Pendulum, DtClass::Stdlib] {
        for seconds in [0, 3600, -18_000, 19_800, 45, 86_399, -86_399] {
            let naive = Naive::new(2024, 6, 15, 10, 20, 30, 123_456).expect("a date");
            let tz = core_tz(seconds).expect("an offset within a day");
            let written = DateTime::new(naive, 0, Some(tz), class);
            let data = pickle::dumps(&convert::datetime_value(&written).expect("a value"), 5)
                .expect("a pickle");
            let read = convert::value_datetime(&pickle::loads(&data).expect("it reads back"))
                .expect("a date-time");
            assert!(
                written.eq(&read).expect("comparable"),
                "{class:?} {seconds}"
            );
            assert_eq!(
                written.utcoffset().expect("an offset"),
                read.utcoffset().expect("an offset"),
                "{class:?} {seconds}"
            );
            // What was read writes the same bytes again.
            let again = pickle::dumps(&convert::datetime_value(&read).expect("a value"), 5)
                .expect("a pickle");
            assert_eq!(again, data, "{class:?} {seconds}");
        }
    }
}
