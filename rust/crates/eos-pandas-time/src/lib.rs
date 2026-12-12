//! pandas 3.1.1 date and time types as EOS uses them, ported by hand: `Timestamp`,
//! `Timedelta`, the offsets `Hour` to `Nano`, `Day` and `DateOffset(days=n)`, the data of
//! `DatetimeIndex` and `TimedeltaIndex`, `to_datetime` and `date_range`.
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
