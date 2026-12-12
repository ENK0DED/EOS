//! pandas 3.1.1 date and time scalars as EOS uses them, ported by hand: `Timestamp`,
//! `Timedelta`, `NaT`, the offsets `Hour` to `Nano`, `Day` and `DateOffset(days=n)`, and the
//! operators between them and Python numbers. Arrays (`DatetimeIndex`, `TimedeltaIndex`),
//! `to_datetime` and `date_range` are not ported yet.
//!
//! Zones come from `eos-time`. See `PORTING.md` for the rules and what is left out.

pub mod dts;
pub mod error;
pub mod nat;
pub mod offsets;
pub mod parse;
pub mod scalar;
pub mod timedelta;
pub mod timestamp;
pub mod unit;
pub mod zone;

pub use error::{PdError, PdResult};
pub use offsets::{Offset, TickUnit, to_offset};
pub use timedelta::Timedelta;
pub use timestamp::Timestamp;
