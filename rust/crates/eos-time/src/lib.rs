//! Dates, durations and time zones of Akkudoktor-EOS: a port of
//! `src/akkudoktoreos/utils/datetimeutil.py` and of the parts of pendulum 3.3.0,
//! python-dateutil 2.9.0, CPython 3.13 `datetime`/`zoneinfo` and tzfpy 2.1.2 it uses.
//!
//! See `PORTING.md` (section `eos-time`) for the choices behind the port.

pub mod calendar;
pub mod clib;
pub mod context;
pub mod datetime;
pub mod datetimeutil;
pub mod dateutil;
pub mod duration;
pub mod error;
pub mod formatter;
pub mod iso8601;
pub mod isoformat;
pub mod location;
pub mod operations;
pub mod parsing;
pub mod pydecimal;
pub mod pyformat;
pub mod pyint;
pub mod pyre;
pub mod pystr;
pub mod strftime;
pub mod timedelta;
pub mod tz;
pub mod tzdb;
pub mod zoneinfo;

mod tzdata_index;
#[rustfmt::skip]
mod unicode_tables;

pub use tzdata_index::{
    BLOB_SHA256 as TZDATA_BLOB_SHA256, TZDATA_IANA_VERSION, TZDATA_PACKAGE_VERSION,
};
