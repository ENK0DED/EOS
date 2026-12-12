//! `akkudoktoreos/core/types.py`: the literal aliases shared by the packages of EOS.

use eos_pydantic::schema::Type;
use eos_pydantic::value::Value;

/// The members of `FillMethod`: how missing values are filled before or after
/// resampling.
pub const FILL_METHOD: [&str; 4] = ["linear", "time", "ffill", "bfill"];

/// The members of `ResampleMethod`: how the samples within a resampling interval are
/// aggregated.
pub const RESAMPLE_METHOD: [&str; 3] = ["first", "mean", "interval_mean"];

/// The members of `BoundaryMode`: whether resampling takes context outside the requested
/// time range.
pub const BOUNDARY_MODE: [&str; 2] = ["strict", "context"];

fn literal(members: &[&str]) -> Type {
    Type::Literal(members.iter().map(|member| Value::from(*member)).collect())
}

/// `FillMethod`, as a field annotation.
#[must_use]
pub fn fill_method() -> Type {
    literal(&FILL_METHOD)
}

/// `ResampleMethod`, as a field annotation.
#[must_use]
pub fn resample_method() -> Type {
    literal(&RESAMPLE_METHOD)
}

/// `BoundaryMode`, as a field annotation.
#[must_use]
pub fn boundary_mode() -> Type {
    literal(&BOUNDARY_MODE)
}
