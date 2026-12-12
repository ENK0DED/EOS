//! Periodic full charge of a stationary battery.
//!
//! Port of `akkudoktoreos/optimization/fullcharge.py`, of its part that needs no date:
//! the constant. Its functions compute deadlines and hold starts from date-times
//! (`DateTime`, `timedelta`) and are not ported here; see "The objective
//! (`eos-objective`)" in `rust/PORTING.md`.

/// A due full charge never has to be finished in less time than this, so the optimizer can
/// still pick a cheap slot even when the deadline is close or already overdue \[h\].
///
/// `fullcharge.py:FULL_CHARGE_MIN_LEAD_HOURS`.
pub const FULL_CHARGE_MIN_LEAD_HOURS: i64 = 24;
