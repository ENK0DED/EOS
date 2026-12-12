//! Household appliance model.
//!
//! Port of `akkudoktoreos/devices/models/appliance.py`.
//!
//! An appliance runs complete cycles. A cycle has a load profile (energy per slot, resampled
//! to the slot grid) that starts at a start slot chosen by the plan. A run that is already
//! in progress is a fixed load from now on. Overlapping cycles add up.

use eos_numeric::{NdArray, py};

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
#[must_use]
pub fn pack_appliances(appliances: &[ApplianceParams], slots: usize) -> PackedAppliances {
    let count = appliances.len();
    // Python: max(..., default=1), then max(width, 1).
    let longest = appliances
        .iter()
        .map(|appliance| appliance.run_energy_wh.len())
        .max();
    let width = py::max(longest.unwrap_or(1), 1);
    let mut run_energy = NdArray::filled(&[count, width], 0.0);
    let mut run_slots = NdArray::filled(&[count], 0_i64);
    let mut pinned = NdArray::filled(&[count, slots], 0.0);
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
    PackedAppliances {
        run_energy,
        run_slots,
        pinned,
    }
}

/// Writes the load curve of one appliance \[Wh per slot\] into `out`.
///
/// - `run_energy`: energy per slot of one cycle, per appliance.
/// - `run_slots`: number of slots of one cycle, per appliance.
/// - `pinned`: fixed load per slot, per appliance.
/// - `starts`: start slots of the appliance's cycles; negative means the cycle is not run.
/// - `appliance`: index of the appliance.
/// - `slots`: number of slots of the horizon.
/// - `out`: result of length `slots`.
///
/// # Panics
///
/// If an index is outside its array. The compiled Python function does not check that.
pub fn appliance_load_wh(
    run_energy: &NdArray<f64>,
    run_slots: &NdArray<i64>,
    pinned: &NdArray<f64>,
    starts: &[i64],
    appliance: usize,
    slots: usize,
    out: &mut [f64],
) {
    for (slot, load) in out[..slots].iter_mut().enumerate() {
        *load = pinned[[appliance, slot]];
    }
    let slots = i64::try_from(slots).expect("a length fits 64 bits");
    for &start in starts {
        if start < 0 {
            continue;
        }
        // A start behind the horizon gives a negative length: nothing is added.
        let length = py::min(run_slots[[appliance]], slots - start);
        for offset in 0..py::max(length, 0) {
            let slot = usize::try_from(start + offset).expect("start and offset are not negative");
            let offset = usize::try_from(offset).expect("the offset is not negative");
            out[slot] += run_energy[[appliance, offset]];
        }
    }
}
