//! Zone objects the Rust types can hold but Python cannot make.
//!
//! `datetime.timezone(offset)` refuses an offset of a day or more when it is made
//! ("offset must be a timedelta strictly between -timedelta(hours=24) and
//! timedelta(hours=24), not datetime.timedelta(days=115740, seconds=64000)."), so no
//! pandas function sees one. The port gives that `ValueError` where such a zone is
//! passed in: every `tz=` argument (`maybe_get_tz`), and the functions that take a
//! `Zone` itself, `tz_localize_to_utc`, `tz_localize_to_utc_single` and
//! `Timestamp::from_value_and_reso`, before anything else. `DatetimeIndex::new` holds the
//! zone it is given, as the constructor of an array of a dtype; the port never panics on
//! it. Fixed offsets Python can make (pendulum's `FixedTimezone`, of any size) are
//! recorded in `pandastime/timestamp_method` ("huge offset").

use eos_time::timedelta::TimeDelta;
use eos_time::tz;

use eos_pandas_time::index::DatetimeIndex;
use eos_pandas_time::timestamp::Timestamp;
use eos_pandas_time::unit::Reso;
use eos_pandas_time::zone::{
    Ambiguous, Nonexistent, TzArg, Zone, tz_localize_to_utc, tz_localize_to_utc_single,
};

fn std_zone(seconds: i64) -> TzArg {
    let offset = TimeDelta::from_whole_seconds(seconds).unwrap_or(TimeDelta::ZERO);
    TzArg::Zone(Zone::Py(tz::std_timezone(offset, None)))
}

fn refusal(repr: &str) -> Option<(&'static str, String)> {
    Some((
        "ValueError",
        format!(
            "offset must be a timedelta strictly between -timedelta(hours=24) and \
             timedelta(hours=24), not {repr}."
        ),
    ))
}

#[test]
fn std_timezone_of_a_day_or_more_is_refused() {
    let cases = [
        (
            10_000_000_000,
            "datetime.timedelta(days=115740, seconds=64000)",
        ),
        (86_400, "datetime.timedelta(days=1)"),
        (-86_400, "datetime.timedelta(days=-1)"),
    ];
    for (seconds, repr) in cases {
        let tz = std_zone(seconds);
        let naive = Timestamp::from_value_and_reso(0, Reso::Ns, None)
            .ok()
            .flatten();
        let localized = naive.map(|t| {
            t.tz_localize(&tz, &Default::default(), &Default::default())
                .err()
                .map(|e| (e.class, e.message))
        });
        assert_eq!(
            localized,
            Some(refusal(repr)),
            "Timestamp.tz_localize {seconds}"
        );
        let index = DatetimeIndex::new(vec![0], Reso::Ns, None)
            .tz_localize(&tz, &Default::default(), &Default::default())
            .err()
            .map(|e| (e.class, e.message));
        assert_eq!(index, refusal(repr), "DatetimeIndex.tz_localize {seconds}");
        let utc = DatetimeIndex::new(vec![0], Reso::Ns, Some(Zone::utc()));
        let converted = utc.tz_convert(&tz).err().map(|e| (e.class, e.message));
        assert_eq!(
            converted,
            refusal(repr),
            "DatetimeIndex.tz_convert {seconds}"
        );
    }
}

#[test]
fn std_timezone_below_a_day_localizes() {
    let tz = std_zone(86_399);
    let index = DatetimeIndex::new(vec![0], Reso::Ns, None)
        .tz_localize(&tz, &Default::default(), &Default::default())
        .map(|d| d.values().to_vec())
        .ok();
    assert_eq!(index, Some(vec![-86_399_000_000_000]));
}

#[test]
fn raw_paths_refuse_a_std_timezone_of_a_day_or_more() {
    let cases = [
        (
            10_000_000_000,
            "datetime.timedelta(days=115740, seconds=64000)",
        ),
        (86_400, "datetime.timedelta(days=1)"),
    ];
    for (seconds, repr) in cases {
        let TzArg::Zone(zone) = std_zone(seconds) else {
            continue;
        };
        let error =
            |r: Result<(), eos_pandas_time::error::PdError>| r.err().map(|e| (e.class, e.message));
        let single = tz_localize_to_utc_single(
            0,
            Some(&zone),
            &Ambiguous::Raise,
            &Nonexistent::Raise,
            Reso::Ns,
        );
        assert_eq!(error(single.map(|_| ())), refusal(repr), "single {seconds}");
        // Python cannot make the zone: the error comes before the value is read.
        let nat = tz_localize_to_utc_single(
            i64::MIN,
            Some(&zone),
            &Ambiguous::Raise,
            &Nonexistent::Raise,
            Reso::Ns,
        );
        assert_eq!(
            error(nat.map(|_| ())),
            refusal(repr),
            "single NaT {seconds}"
        );
        let array = tz_localize_to_utc(
            &[0],
            Some(&zone),
            &Ambiguous::Raise,
            &Nonexistent::Raise,
            Reso::Ns,
        );
        assert_eq!(error(array.map(|_| ())), refusal(repr), "array {seconds}");
        let boxed = Timestamp::from_value_and_reso(0, Reso::Ns, Some(&zone));
        assert_eq!(error(boxed.map(|_| ())), refusal(repr), "box {seconds}");
    }
}
