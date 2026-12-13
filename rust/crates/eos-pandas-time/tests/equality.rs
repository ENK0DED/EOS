//! `PartialEq`, `Eq`, `Hash` and the ordering of `Timestamp`, `Timedelta` and `Offset`
//! agree with pandas `==` and with `compare`.
//!
//! The values and the expected answers are those of `pandastime/binary` (`m0` to `m14`):
//! `Timedelta(hours=1) == Timedelta(3600, "s")`, `Hour(1) == Minute(60)`, `Day(1) !=
//! Hour(24)`, a timestamp equal across units and zones, a naive one equal to no aware one.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;

use eos_pandas_time::offsets::{Offset, TickUnit, to_offset};
use eos_pandas_time::timedelta::{TdInput, Timedelta};
use eos_pandas_time::timestamp::{CmpOp, NewArgs, Timestamp, TsInput};
use eos_pandas_time::unit::Reso;
use eos_pandas_time::zone::TzArg;

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn td(text: &str) -> Timedelta {
    Timedelta::new(&TdInput::Str(text.to_owned()), None)
        .ok()
        .flatten()
        .unwrap_or_else(|| Timedelta::from_value_and_reso(0, Reso::Ns).unwrap_or_else(|_| panic!()))
}

fn ts(text: &str, tz: Option<&str>) -> Timestamp {
    let args = NewArgs {
        tz: tz.map(|t| TzArg::Str(t.to_owned())),
        ..NewArgs::default()
    };
    Timestamp::new(&TsInput::Str(text.to_owned()), &args)
        .ok()
        .flatten()
        .unwrap_or_else(|| panic!("no timestamp for {text}"))
}

fn raw_ts(value: i64, reso: Reso) -> Timestamp {
    Timestamp::from_value_and_reso(value, reso, None)
        .ok()
        .flatten()
        .unwrap_or_else(|| panic!("no timestamp for {value}"))
}

/// The bundled zone data, as the golden replays use it.
fn bundled<T>(run: impl FnOnce() -> T) -> T {
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
    with_context(context, run)
}

#[test]
fn timedelta_equality_goes_by_elapsed_time() {
    let hour = td("1h");
    let seconds = Timedelta::from_value_and_reso(3600, Reso::S).unwrap_or_else(|_| panic!());
    let millis = Timedelta::from_value_and_reso(3_600_000, Reso::Ms).unwrap_or_else(|_| panic!());
    assert_eq!(hour, seconds);
    assert_eq!(seconds, millis);
    assert_eq!(hash_of(&hour), hash_of(&seconds));
    assert_eq!(hash_of(&seconds), hash_of(&millis));
    assert!(hour.compare(Some(&seconds), CmpOp::Eq));
    assert_eq!(hour.hash_key(), seconds.hash_key());
    let day = td("1 days");
    assert_ne!(hour, day);
    assert!(hour < day);
    assert!(seconds < day);
    assert_eq!(hour.cmp(&seconds), std::cmp::Ordering::Equal);
}

#[test]
fn offset_equality_follows_pandas() {
    let hour = Offset::Tick(TickUnit::Hour, 1);
    let minutes = Offset::Tick(TickUnit::Minute, 60);
    assert_eq!(hour, minutes);
    assert_eq!(hash_of(&hour), hash_of(&minutes));
    assert_eq!(to_offset("1h").ok(), to_offset("60min").ok());
    assert_ne!(Offset::Day(1), Offset::Tick(TickUnit::Hour, 24));
    assert_ne!(Offset::Day(1), Offset::DateOffset { n: 1, days: 1 });
    assert_eq!(Offset::Day(2), Offset::Day(2));
    assert_ne!(
        Offset::DateOffset { n: 2, days: 5 },
        Offset::DateOffset { n: 1, days: 10 }
    );
    assert_eq!(
        hash_of(&Offset::DateOffset { n: 2, days: 5 }),
        hash_of(&Offset::DateOffset { n: 2, days: 5 })
    );
    assert_ne!(
        Offset::Tick(TickUnit::Hour, 1),
        Offset::Tick(TickUnit::Hour, 2)
    );
    // Each field on its own: `Day(1) != Day(2)`, `DateOffset(days=1) != DateOffset(days=2)`.
    assert_ne!(Offset::Day(1), Offset::Day(2));
    assert_ne!(
        Offset::DateOffset { n: 1, days: 1 },
        Offset::DateOffset { n: 1, days: 2 }
    );
    assert_ne!(
        Offset::DateOffset { n: 1, days: 1 },
        Offset::DateOffset { n: 2, days: 1 }
    );
}

#[test]
fn offset_equality_is_defined_where_python_raises() {
    // `Hour(4 * 10**18) == Hour(4 * 10**18)` raises `OutOfBoundsTimedelta` in Python
    // (`scalar::compare`); as a Rust key the length in nanoseconds decides.
    let huge = Offset::Tick(TickUnit::Hour, 4_000_000_000_000_000_000);
    assert_eq!(huge, huge.clone());
    assert_ne!(
        huge,
        Offset::Tick(TickUnit::Hour, -4_000_000_000_000_000_000)
    );
    assert_ne!(
        Offset::Tick(TickUnit::Nano, i64::MIN),
        Offset::Tick(TickUnit::Second, i64::MIN)
    );
}

#[test]
fn timestamp_equality_goes_by_instant_and_awareness() {
    bundled(timestamp_equality);
}

fn timestamp_equality() {
    let ns = ts("2024-06-15T10:20:30", None);
    let s = raw_ts(1_718_446_830, Reso::S);
    assert_eq!(ns, s);
    assert_eq!(hash_of(&ns), hash_of(&s));
    assert_eq!(ns.compare(Some(&s), CmpOp::Eq).ok(), Some(true));
    let berlin = ts("2024-06-15T10:20:30", Some("Europe/Berlin"));
    let utc = ts("2024-06-15T08:20:30", Some("UTC"));
    assert_eq!(berlin, utc);
    assert_eq!(hash_of(&berlin), hash_of(&utc));
    assert_eq!(berlin.hash_key().ok(), utc.hash_key().ok());
    // Naive and aware: never equal, no ordering (pandas raises TypeError).
    let naive_utc = ts("2024-06-15T08:20:30", None);
    assert_ne!(naive_utc, utc);
    assert_eq!(naive_utc.partial_cmp(&utc), None);
    assert_eq!(naive_utc.compare(Some(&utc), CmpOp::Eq).ok(), Some(false));
    assert!(naive_utc.compare(Some(&utc), CmpOp::Lt).is_err());
    assert!(naive_utc < ns);
    assert!(utc > ts("2024-06-15T08:20:29.999999999", Some("UTC")));
}
