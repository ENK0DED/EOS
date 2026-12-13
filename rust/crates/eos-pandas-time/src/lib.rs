//! pandas 3.1.1 date and time scalars as EOS uses them, ported by hand: `Timestamp`,
//! `Timedelta`, `NaT`, the offsets `Hour` to `Nano`, `Day` and `DateOffset(days=n)`, and the
//! operators between them and Python numbers; the data of `DatetimeIndex` and
//! `TimedeltaIndex` (int64 values, a unit, a zone) with their element-wise operations and
//! operators; `pd.date_range`, `pd.to_datetime`, `pd.DatetimeIndex(list)` and
//! `pd.Index(list)` for the inputs EOS passes.
//!
//! Zones come from `eos-time`. See `PORTING.md` for the rules and what is left out.

mod cache;
pub mod construct;
pub mod dts;
pub mod error;
pub mod index;
pub mod indexops;
pub mod nat;
pub mod offsets;
pub mod parse;
pub mod range;
pub mod scalar;
pub mod strptime;
pub mod timedelta;
pub mod timestamp;
pub mod todatetime;
pub mod unit;
pub mod warn;
pub mod zone;

pub use error::{PdError, PdResult};
pub use offsets::{Offset, TickUnit, to_offset};
pub use timedelta::Timedelta;
pub use timestamp::Timestamp;
