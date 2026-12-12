//! Expected direct PV-to-load consumption within a slot.
//!
//! Port of `akkudoktoreos/optimization/kernel/selfconsumption.py`.
//!
//! The EOS load table holds, for a mean load, the probability of each one-minute load
//! level. The direct consumption of a slot is the expectation of `min(load, pv)` over that
//! distribution, with the load levels rescaled to keep the forecast mean exactly.
//!
//! The table is data of the reference (`data/regular_grid_interpolator.pkl`, read through
//! `prediction/interpolator.py`). Here it is the file `data/load_table.bin` of this crate,
//! written by `python -m parity.loadtable` from the reference and compiled in. The golden
//! case `kernel/selfconsumption/load_table` proves that it holds the same bits.

use std::sync::OnceLock;

use eos_models::Error;
use eos_models::error::signed;
use eos_numeric::unchecked::Unchecked;
use eos_numeric::{NdArray, njit, py};

/// The load table file: `EOSLOADT`, the number of mean loads and of levels as 64 bit
/// little endian ints, then the mean load axis, the levels and the probabilities (row by
/// row) as little endian doubles.
const LOAD_TABLE: &[u8] = include_bytes!("../data/load_table.bin");

/// The first bytes of the load table file.
const MAGIC: &[u8] = b"EOSLOADT";

/// The load table: for a mean load the probability of each one-minute load level.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadTable {
    /// Mean load axis \[W\].
    pub axis: Vec<f64>,
    /// Minute load levels \[W\].
    pub levels: Vec<f64>,
    /// Probabilities, shape `(axis.len(), levels.len())`.
    pub values: NdArray<f64>,
}

/// Reads the next 8 bytes of the file.
fn take8(bytes: &mut &[u8]) -> [u8; 8] {
    let (head, rest) = bytes
        .split_first_chunk::<8>()
        .expect("the load table file is complete");
    *bytes = rest;
    *head
}

/// Reads the next `count` doubles of the file.
fn take_floats(bytes: &mut &[u8], count: usize) -> Vec<f64> {
    (0..count)
        .map(|_| f64::from_le_bytes(take8(bytes)))
        .collect()
}

/// Reads the load table file.
fn parse(mut bytes: &[u8]) -> LoadTable {
    assert!(
        bytes.starts_with(MAGIC),
        "data/load_table.bin is not a load table"
    );
    bytes = &bytes[MAGIC.len()..];
    let mut count = || usize::try_from(u64::from_le_bytes(take8(&mut bytes))).expect("a length");
    let rows = count();
    let columns = count();
    let axis = take_floats(&mut bytes, rows);
    let levels = take_floats(&mut bytes, columns);
    let values = take_floats(&mut bytes, rows * columns);
    assert!(bytes.is_empty(), "data/load_table.bin has bytes left over");
    LoadTable {
        axis,
        levels,
        values: NdArray::from_vec(&[rows, columns], values).expect("rows times columns values"),
    }
}

/// Returns the load table as `(mean_load_axis, minute_load_levels, probabilities)`.
///
/// Port of `selfconsumption.py:load_table`.
///
/// It is read once; every call returns the same table, like the cached interpolator of the
/// reference.
#[must_use]
pub fn load_table() -> &'static LoadTable {
    static TABLE: OnceLock<LoadTable> = OnceLock::new();
    TABLE.get_or_init(|| parse(LOAD_TABLE))
}

/// Returns the expected direct PV-to-load power \[W\] of a slot.
///
/// Port of `selfconsumption.py:expected_direct_power_w`, compiled code.
///
/// - `mean_load_w`: mean load power of the slot \[W\].
/// - `pv_power_w`: mean PV power of the slot \[W\].
/// - `axis`: mean load axis of the table.
/// - `levels`: minute load levels of the table \[W\].
/// - `values`: probability table `(axis.len(), levels.len())`.
///
/// Without levels the result is `+0.0`: no probability is summed.
///
/// # Errors
///
/// `ZeroDivisionError` if the two axis values around the load are equal. An axis of one
/// value always fails so: compiled code counts the index -1 from the end, which is the
/// same value again.
///
/// The table is read without a check, see [`eos_numeric::unchecked`]: an empty axis, or
/// `values` with fewer rows than the axis or fewer columns than there are levels, is read
/// outside the array ([`Error::Undefined`]) unless the place is still inside `values`
/// (the value there is then used, as in the reference).
pub fn expected_direct_power_w(
    mean_load_w: f64,
    pv_power_w: f64,
    axis: &[f64],
    levels: &[f64],
    values: &NdArray<f64>,
) -> Result<f64, Error> {
    let axis = Unchecked::slice("axis", axis);
    let values: Unchecked<'_, f64, 2> = Unchecked::of("values", values)?;
    let mean_load_w = py::max(mean_load_w, 0.0);
    let pv_power_w = py::max(pv_power_w, 0.0);
    if mean_load_w == 0.0 || pv_power_w == 0.0 {
        return Ok(0.0);
    }
    let count = signed(axis.shape()[0]);
    let bounded = py::min(py::max(mean_load_w, axis.get(0_i64)?), axis.get(count - 1)?);
    // Interval with axis[i] <= x < axis[i + 1]; the last interval also takes the end point.
    let mut row = 0;
    for position in 0..count {
        if axis.get(position)? <= bounded {
            row = position;
        }
    }
    if row > count - 2 {
        row = count - 2;
    }
    let row_distance = njit::true_div(
        bounded - axis.get(row)?,
        axis.get(row + 1)? - axis.get(row)?,
    )?;
    let weight_low = 1.0 - row_distance;
    // The levels are grid points of the second axis, so the bilinear lookup reduces to a
    // linear blend of two table rows. Probabilities are normalized by their sum below.
    // The rows are read per level, so a table without levels is not read at all.
    let blend = |level: usize| -> Result<f64, Error> {
        let value =
            values.get((row, level))? * weight_low + values.get((row + 1, level))? * row_distance;
        Ok(if value < 0.0 { 0.0 } else { value })
    };
    let mut probability_sum = 0.0;
    let mut weighted_level_sum = 0.0;
    for (level, &load) in levels.iter().enumerate() {
        let value = blend(level)?;
        probability_sum += value;
        weighted_level_sum += value * load;
    }
    if probability_sum <= 0.0 {
        return Ok(0.0);
    }
    let modeled_mean_w = weighted_level_sum / probability_sum;
    if modeled_mean_w <= 0.0 {
        return Ok(0.0);
    }
    // Rescale the load levels to keep the forecast mean exactly.
    let level_scale = mean_load_w / modeled_mean_w;
    let mut expected_w = 0.0;
    for (level, &load) in levels.iter().enumerate() {
        expected_w += blend(level)? * py::min(load * level_scale, pv_power_w);
    }
    let expected_w = expected_w / probability_sum;
    Ok(py::min(
        py::max(expected_w, 0.0),
        py::min(mean_load_w, pv_power_w),
    ))
}
