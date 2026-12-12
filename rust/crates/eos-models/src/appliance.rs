//! Household appliance model.
//!
//! Port of `akkudoktoreos/devices/models/appliance.py`.
//!
//! An appliance runs complete cycles. A cycle has a load profile (energy per slot, resampled
//! to the slot grid) that starts at a start slot chosen by the plan. A run that is already
//! in progress is a fixed load from now on. Overlapping cycles add up.

use eos_numeric::unchecked::{Unchecked, UncheckedMut};
use eos_numeric::{NdArray, py};

use crate::error::{Error, compiled_ints, signed};

/// Parameters of a household appliance.
#[derive(Debug, Clone, PartialEq)]
pub struct ApplianceParams {
    /// Energy per slot of one complete cycle \[Wh\], from its start slot on.
    pub run_energy_wh: Vec<f64>,
    /// Fixed load per slot of the horizon \[Wh\], e.g. the remainder of a run in progress;
    /// `None` for none.
    pub pinned_load_wh: Option<Vec<f64>>,
}

/// The parameters of appliances, flattened into arrays.
#[derive(Debug, Clone, PartialEq)]
pub struct PackedAppliances {
    /// Energy per slot of one cycle, shape `(n, longest run)`, padded with 0.
    pub run_energy: NdArray<f64>,
    /// Number of slots of one cycle, shape `(n,)`.
    pub run_slots: NdArray<i64>,
    /// Fixed load per slot, shape `(n, slots)`.
    pub pinned: NdArray<f64>,
}

/// Flattens appliance parameters into `(run_energy, run_slots, pinned)`.
///
/// Port of `appliance.py:pack_appliances`.
///
/// # Errors
///
/// `ValueError` of numpy for a number of slots it has no array for ("Maximum allowed
/// dimension exceeded" above `i64::MAX`, "array is too big; ..." for more bytes than
/// that). [`Error::Undefined`] for an array of more than 2^35 bytes, see
/// [`Error::Undefined`].
pub fn pack_appliances(
    appliances: &[ApplianceParams],
    slots: usize,
) -> Result<PackedAppliances, Error> {
    let count = appliances.len();
    // Python: max(..., default=1), then max(width, 1).
    let longest = appliances
        .iter()
        .map(|appliance| appliance.run_energy_wh.len())
        .max();
    let width = py::max(longest.unwrap_or(1), 1);
    let mut run_energy = NdArray::try_filled(&[count, width], 0.0)?;
    let mut run_slots = NdArray::try_filled(&[count], 0_i64)?;
    let mut pinned = NdArray::try_filled(&[count, slots], 0.0)?;
    for (index, appliance) in appliances.iter().enumerate() {
        for (offset, &energy) in appliance.run_energy_wh.iter().enumerate() {
            run_energy[[index, offset]] = energy;
        }
        run_slots[[index]] =
            i64::try_from(appliance.run_energy_wh.len()).expect("a length fits 64 bits");
        if let Some(pinned_load_wh) = &appliance.pinned_load_wh {
            let length = py::min(slots, pinned_load_wh.len());
            for (slot, &load) in pinned_load_wh[..length].iter().enumerate() {
                pinned[[index, slot]] = load;
            }
        }
    }
    Ok(PackedAppliances {
        run_energy,
        run_slots,
        pinned,
    })
}

/// Writes the load curve of one appliance \[Wh per slot\] into `out`.
///
/// Port of `appliance.py:appliance_load_wh`, compiled code.
///
/// - `run_energy`: energy per slot of one cycle, per appliance.
/// - `run_slots`: number of slots of one cycle, per appliance.
/// - `pinned`: fixed load per slot, per appliance.
/// - `starts`: start slots of the appliance's cycles; negative means the cycle is not run.
/// - `appliance`: index of the appliance.
/// - `slots`: number of slots of the horizon.
/// - `out`: result of length `slots`.
///
/// # Errors
///
/// See [`Error`]: an index outside its array, e.g. an appliance the arrays do not hold or
/// an `out` shorter than `slots`. What was written before stays written.
pub fn appliance_load_wh(
    run_energy: &NdArray<f64>,
    run_slots: &NdArray<i64>,
    pinned: &NdArray<f64>,
    starts: &[i64],
    appliance: usize,
    slots: usize,
    out: &mut [f64],
) -> Result<(), Error> {
    appliance_load_of_row_wh(
        run_energy,
        run_slots,
        pinned,
        Unchecked::slice("starts", starts),
        appliance,
        slots,
        out,
    )
}

/// Writes the load curve of one appliance like [`appliance_load_wh`], with the start slots
/// as compiled code hands them over: `plan_starts[appliance]`, a row of the plan's array
/// that is not checked to exist.
///
/// The call of `appliance.py:appliance_load_wh` in `core.py:run_plan`.
///
/// # Errors
///
/// Like [`appliance_load_wh`].
pub fn appliance_load_of_row_wh(
    run_energy: &NdArray<f64>,
    run_slots: &NdArray<i64>,
    pinned: &NdArray<f64>,
    starts: Unchecked<'_, i64, 1>,
    appliance: usize,
    slots: usize,
    out: &mut [f64],
) -> Result<(), Error> {
    let run_energy: Unchecked<'_, f64, 2> = Unchecked::of("run_energy", run_energy)?;
    let run_slots: Unchecked<'_, i64, 1> = Unchecked::of("run_slots", run_slots)?;
    let pinned: Unchecked<'_, f64, 2> = Unchecked::of("pinned", pinned)?;
    compiled_ints(&[appliance, slots])?;
    let mut out = UncheckedMut::slice("out", out);
    for slot in 0..slots {
        out.set(slot, pinned.get([appliance, slot])?)?;
    }
    let slots = signed(slots);
    for position in 0..starts.shape()[0] {
        let start = starts.get(position)?;
        if start < 0 {
            continue;
        }
        // A start behind the horizon gives a negative length: nothing is added.
        let length = py::min(run_slots.get(appliance)?, slots - start);
        for offset in 0..py::max(length, 0) {
            let slot = start + offset;
            out.set(slot, out.get(slot)? + run_energy.get((appliance, offset))?)?;
        }
    }
    Ok(())
}
