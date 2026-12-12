//! Thermal device: a heat pump with a room model, planned like a battery.
//!
//! Port of `akkudoktoreos/devices/models/thermal.py`.
//!
//! The state is the temperature vector of the room model: room and building mass (`direct`
//! heating, 2 states) plus the air node of an air distribution (3 states). One slot of the
//! model is the exact discretisation of the linear dynamics
//!
//! ```text
//! T[k+1] = A[k] T[k] + B[k] Q[k] + E[k] T_out[k]
//! ```
//!
//! with matrices built before the planning; `Q` is the heat delivered during the slot \[W\].
//! The decision of a slot is the heat power: any value from 0 up to the maximum power of
//! the slot (the last operating point of its table). The run time `d = min(Q / Q_first, 1)`
//! is the fraction of the slot the compressor runs, at its first operating point or, above
//! it, at its load.
//!
//! Electricity follows from the heat through a per-slot table of operating points
//! `(heat, electric power)`, interpolated linearly and never extrapolated, with the chord
//! from (0 W, 0 W) to the first point below it (time sharing), plus the electricity that
//! does not depend on the heat: standby and the circulation of the distribution in every
//! slot, the auxiliaries scaled with the run time, and the energy of a start. The start
//! energy is the ramp `max(0, d[k] - d[k-1])` times the energy of one start.
//!
//! The electricity of the slot is load of the house, added to the base load by the kernel.
//! The temperatures never depend on the electric state, so the thermal trajectory of a
//! plan is computed in a pass of its own before the house is simulated.
//!
//! The `data` tuple of the compiled Python functions (entries `D_*`) is [`ThermalArrays`]
//! here, with one field per entry.

use eos_numeric::pyfmt::shape_repr;
use eos_numeric::{NdArray, np, py};

use crate::error::{Error, wrapped_index};

/// Heat below this power counts as "not running" \[W\]; also the tolerance at the support
/// limits.
pub const RUN_TOLERANCE_W: f64 = 1e-5;

/// Tolerance of the electric power limit \[W\] (rounding of the cut of the operating table).
pub const ELECTRIC_LIMIT_TOLERANCE_W: f64 = 1e-6;

/// Widths of the first two tiers of the shortfall below the comfort minimum \[K\]; the
/// third is open.
pub const UNDER_TIER_WIDTHS_K: [f64; 2] = [0.5, 1.0];

/// Entry of [`ThermalArrays::scalars`]: additional electric power at the run share 1 \[W\].
pub const S_AUXILIARY_W: usize = 0;
/// Entry of [`ThermalArrays::scalars`]: energy of one full start \[Wh\].
pub const S_STARTUP_WH: usize = 1;
/// Entry of [`ThermalArrays::scalars`]: warm-up time of a full start \[s\].
pub const S_WARMUP_S: usize = 2;
/// Entry of [`ThermalArrays::scalars`]: electric power limit \[W\].
pub const S_LIMIT_W: usize = 3;

/// Status of [`run_thermal`]: 0 is fine, otherwise the 1-based slot with unsupported heat.
pub const STATUS_OK: usize = 0;

/// The arguments of the Python constructor `ThermalParams(...)`: parameters and forecasts
/// of one thermal device as they are given. Every series has one value per slot.
///
/// [`ThermalParams::new`] validates them. The descriptions of the fields are at
/// [`ThermalParams`].
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalParamsArgs {
    /// Temperatures at slot 0 (2 or 3 states).
    pub initial_temperature_c: Vec<f64>,
    /// `(slots, n, n)` transition matrices.
    pub dynamics_a: NdArray<f64>,
    /// `(slots, n)` effect of 1 W of delivered heat.
    pub dynamics_b: NdArray<f64>,
    /// `(slots, n)` effect of the outdoor temperature.
    pub dynamics_e: NdArray<f64>,
    /// Outdoor temperature per slot.
    pub outdoor_c: Vec<f64>,
    /// Hours covered by each slot.
    pub slot_hours: Vec<f64>,
    /// Lower room temperature bound per slot.
    pub comfort_min_c: Vec<f64>,
    /// Upper room temperature bound per slot.
    pub comfort_max_c: Vec<f64>,
    /// `(slots, points)` heat of the operating points.
    pub operating_heat_w: NdArray<f64>,
    /// `(slots, points)` compressor electric power at those heats.
    pub operating_electric_w: NdArray<f64>,
    /// Number of operating points per slot.
    pub operating_count: Vec<i64>,
    /// Heat capacity of each state.
    pub capacity_wh_per_k: Vec<f64>,
    /// Temperatures the building should have at the end of the horizon.
    pub reference_temperature_c: Vec<f64>,
    /// Protection minimum per slot; `None` for none (`-inf`).
    pub protection_min_c: Option<Vec<f64>>,
    /// True where the heat pump must not run; `None` for nowhere.
    pub blocked: Option<Vec<bool>>,
    /// Electric power in every slot independent of the heat; `None` for 0.
    pub fixed_power_w: Option<Vec<f64>>,
    /// Whether the heat pump was running before slot 0.
    pub initial_running: bool,
    /// Additional electric power at the run share 1.
    pub running_auxiliary_power_w: f64,
    /// Energy of one full start.
    pub startup_energy_wh: f64,
    /// Warm-up time of a full start.
    pub startup_warmup_s: f64,
    /// Electric power the heat source may draw in a running slot; `inf` = no limit.
    pub max_electric_power_w: f64,
    /// Heat that holds the reference state.
    pub reference_heat_w: f64,
    /// `(slots, 3)` weight of the shortfall per tier; `None` for 1.
    pub under_weight: Option<NdArray<f64>>,
    /// Name of the device.
    pub name: String,
    /// `(slots, points)` expected defrosts per run hour; `None` without `frost_physics`.
    pub defrost_rate_per_hour: Option<NdArray<f64>>,
    /// `(slots, points)` electricity the defrosts add; `None` without `frost_physics`.
    pub defrost_electric_w: Option<NdArray<f64>>,
    /// Quality flags of the defrost correction.
    pub defrost_flags: Vec<String>,
}

impl ThermalParamsArgs {
    /// Returns the arguments with the defaults of the Python dataclass for all that are
    /// optional there: no protection minimum, nothing blocked, no fixed power, not running
    /// before, no auxiliaries and no start energy, no electric limit, no reference heat,
    /// weights of 1, the name `heat_pump`, no defrost data.
    #[expect(
        clippy::too_many_arguments,
        reason = "the required arguments of the Python constructor"
    )]
    #[must_use]
    pub fn new(
        initial_temperature_c: Vec<f64>,
        dynamics_a: NdArray<f64>,
        dynamics_b: NdArray<f64>,
        dynamics_e: NdArray<f64>,
        outdoor_c: Vec<f64>,
        slot_hours: Vec<f64>,
        comfort_min_c: Vec<f64>,
        comfort_max_c: Vec<f64>,
        operating_heat_w: NdArray<f64>,
        operating_electric_w: NdArray<f64>,
        operating_count: Vec<i64>,
        capacity_wh_per_k: Vec<f64>,
        reference_temperature_c: Vec<f64>,
    ) -> Self {
        Self {
            initial_temperature_c,
            dynamics_a,
            dynamics_b,
            dynamics_e,
            outdoor_c,
            slot_hours,
            comfort_min_c,
            comfort_max_c,
            operating_heat_w,
            operating_electric_w,
            operating_count,
            capacity_wh_per_k,
            reference_temperature_c,
            protection_min_c: None,
            blocked: None,
            fixed_power_w: None,
            initial_running: false,
            running_auxiliary_power_w: 0.0,
            startup_energy_wh: 0.0,
            startup_warmup_s: 0.0,
            max_electric_power_w: f64::INFINITY,
            reference_heat_w: 0.0,
            under_weight: None,
            name: "heat_pump".to_owned(),
            defrost_rate_per_hour: None,
            defrost_electric_w: None,
            defrost_flags: Vec::new(),
        }
    }
}

/// Marks a value that only [`ThermalParams::new`] creates.
#[derive(Debug, Clone, Copy)]
struct Validated;

/// Parameters and forecasts of one thermal device, validated. Every series has one value
/// per slot.
///
/// This is the Python dataclass after its `__post_init__`: every optional array holds its
/// default and `blocked` includes the slots without operating points. It is created by
/// [`ThermalParams::new`] only. Like the frozen Python dataclass it is not meant to be
/// changed: a changed field skips the validation.
#[derive(Debug, Clone)]
pub struct ThermalParams {
    /// Temperatures at slot 0, room first, then building mass, then the air node
    /// (`n` = 2 or 3).
    pub initial_temperature_c: Vec<f64>,
    /// `(slots, n, n)` transition matrices.
    pub dynamics_a: NdArray<f64>,
    /// `(slots, n)` effect of 1 W of delivered heat \[K/W\] over the slot.
    pub dynamics_b: NdArray<f64>,
    /// `(slots, n)` effect of the outdoor temperature.
    pub dynamics_e: NdArray<f64>,
    /// Outdoor temperature per slot \[°C\].
    pub outdoor_c: Vec<f64>,
    /// Hours covered by each slot (slot 0 may be shorter) \[h\].
    pub slot_hours: Vec<f64>,
    /// Lower room temperature bound per slot \[°C\]; the room temperature at the start of a
    /// slot is held against the bound of that slot, the final one against the last slot's.
    pub comfort_min_c: Vec<f64>,
    /// Upper room temperature bound per slot \[°C\].
    pub comfort_max_c: Vec<f64>,
    /// `(slots, points)` heat of the operating points, ascending in a row, padded with the
    /// last value; the heat between 0 and the first point is time sharing.
    pub operating_heat_w: NdArray<f64>,
    /// `(slots, points)` compressor electric power at those heats \[W\].
    pub operating_electric_w: NdArray<f64>,
    /// Number of operating points per slot; 0 = the heat pump cannot run.
    pub operating_count: Vec<i64>,
    /// Heat capacity of each state \[Wh/K\] (converts temperature differences into stored
    /// heat).
    pub capacity_wh_per_k: Vec<f64>,
    /// Temperatures the building should have at the end of the horizon; the end value of
    /// the stored heat is measured against it.
    pub reference_temperature_c: Vec<f64>,
    /// Protection minimum of the room temperature per slot \[°C\] (damp or frost protection,
    /// below the comfort minimum); `-inf` for none.
    pub protection_min_c: Vec<f64>,
    /// True where the heat pump must not run (barred by the user or the grid operator,
    /// outside the operating range, or without operating points).
    pub blocked: Vec<bool>,
    /// Electric power in every slot independent of the heat: standby and circulation \[W\].
    pub fixed_power_w: Vec<f64>,
    /// Whether the heat pump was running before slot 0: the run share before slot 0 is 1 if
    /// so, else 0 (decides the start energy of the first slot).
    pub initial_running: bool,
    /// Additional electric power at the run share 1 \[W\]; it scales with the share.
    pub running_auxiliary_power_w: f64,
    /// Energy of one full start (ramp 1) \[Wh\].
    pub startup_energy_wh: f64,
    /// Warm-up time of a full start at the compressor power of the slot \[s\].
    pub startup_warmup_s: f64,
    /// Electric power the heat source may draw in a running slot \[W\]: the electricity of
    /// the slot (compressor, standby, circulation, auxiliaries and the energy of the start)
    /// divided by its hours. `inf` = no limit.
    pub max_electric_power_w: f64,
    /// Heat that holds the reference state \[W\]; the end value is only active where this
    /// is positive (a heating load exists).
    pub reference_heat_w: f64,
    /// `(slots, 3)` weight of a Kelvin hour below the comfort minimum per tier of the
    /// shortfall ([`UNDER_TIER_WIDTHS_K`]) and slot, relative to the comfort price.
    pub under_weight: NdArray<f64>,
    /// Name of the device.
    pub name: String,
    /// `(slots, points)` expected defrosts per run hour at each operating point (defrost
    /// mode `frost_physics`); `None` without it. Output only.
    pub defrost_rate_per_hour: Option<NdArray<f64>>,
    /// `(slots, points)` part of `operating_electric_w` that the defrosts add at each
    /// point \[W\]; `None` without `frost_physics`.
    pub defrost_electric_w: Option<NdArray<f64>>,
    /// Quality flags of the defrost correction (why it was skipped, if so).
    pub defrost_flags: Vec<String>,
    /// Keeps the type from being built without the validation.
    validated: Validated,
}

/// The flat arrays of the compiled functions: the `data` tuple of the Python module, one
/// field per entry `D_*`, in its order.
#[derive(Debug, Clone, Copy)]
pub struct ThermalArrays<'a> {
    /// `D_A`: `(slots, n, n)` transition matrices.
    pub a: &'a NdArray<f64>,
    /// `D_B`: `(slots, n)` effect of the delivered heat.
    pub b: &'a NdArray<f64>,
    /// `D_E`: `(slots, n)` effect of the outdoor temperature.
    pub e: &'a NdArray<f64>,
    /// `D_OUTDOOR`: outdoor temperature per slot.
    pub outdoor: &'a [f64],
    /// `D_HOURS`: hours of each slot.
    pub hours: &'a [f64],
    /// `D_OP_HEAT`: `(slots, points)` heat of the operating points.
    pub op_heat: &'a NdArray<f64>,
    /// `D_OP_ELECTRIC`: `(slots, points)` electric power of the operating points.
    pub op_electric: &'a NdArray<f64>,
    /// `D_OP_COUNT`: number of operating points per slot.
    pub op_count: &'a [i64],
    /// `D_FIXED_W`: electric power independent of the heat per slot.
    pub fixed_w: &'a [f64],
    /// `D_SCALARS`: the scalars, entries `S_*`.
    pub scalars: [f64; 4],
}

/// Returns the error of an array that does not have the expected shape.
fn check_shape(name: &str, shape: &[usize], expected: &[usize]) -> Result<(), Error> {
    if shape == expected {
        Ok(())
    } else {
        Err(Error::Value(format!(
            "{name} has shape {}, expected {}.",
            shape_repr(shape),
            shape_repr(expected)
        )))
    }
}

impl ThermalParams {
    /// Validates the shapes and values of the arguments, like `ThermalParams.__post_init__`.
    ///
    /// # Errors
    ///
    /// `ValueError` with the message of the reference: for a number of states other than 2
    /// or 3, an array of another shape than the horizon and the states give, operating
    /// counts outside of `0 ... points`, operating points that descend or are negative, a
    /// capacity or slot duration that is not positive and a negative electric limit.
    pub fn new(args: ThermalParamsArgs) -> Result<Self, Error> {
        let states = args.initial_temperature_c.len();
        if states != 2 && states != 3 {
            return Err(Error::Value(format!(
                "A thermal device has 2 (direct) or 3 (air distribution) states, got {states}. \
                 Water and buffer distributions are not supported."
            )));
        }
        let slots = args.outdoor_c.len();
        check_shape(
            "dynamics_a",
            args.dynamics_a.shape(),
            &[slots, states, states],
        )?;
        check_shape("dynamics_b", args.dynamics_b.shape(), &[slots, states])?;
        check_shape("dynamics_e", args.dynamics_e.shape(), &[slots, states])?;
        check_shape("slot_hours", &[args.slot_hours.len()], &[slots])?;
        check_shape("comfort_min_c", &[args.comfort_min_c.len()], &[slots])?;
        check_shape("comfort_max_c", &[args.comfort_max_c.len()], &[slots])?;
        let protection_min_c = args
            .protection_min_c
            .unwrap_or_else(|| vec![f64::NEG_INFINITY; slots]);
        check_shape("protection_min_c", &[protection_min_c.len()], &[slots])?;
        let fixed_power_w = args.fixed_power_w.unwrap_or_else(|| vec![0.0; slots]);
        check_shape("fixed_power_w", &[fixed_power_w.len()], &[slots])?;
        check_shape(
            "capacity_wh_per_k",
            &[args.capacity_wh_per_k.len()],
            &[states],
        )?;
        check_shape(
            "reference_temperature_c",
            &[args.reference_temperature_c.len()],
            &[states],
        )?;
        let under_weight = args
            .under_weight
            .unwrap_or_else(|| NdArray::filled(&[slots, 3], 1.0));
        check_shape("under_weight", under_weight.shape(), &[slots, 3])?;
        let points = match *args.operating_heat_w.shape() {
            [rows, points] if rows == slots => points,
            _ => {
                return Err(Error::value(
                    "operating_heat_w must have shape (slots, points).",
                ));
            }
        };
        check_shape(
            "operating_electric_w",
            args.operating_electric_w.shape(),
            &[slots, points],
        )?;
        if let Some(rate) = &args.defrost_rate_per_hour {
            check_shape("defrost_rate_per_hour", rate.shape(), &[slots, points])?;
        }
        if let Some(extra) = &args.defrost_electric_w {
            check_shape("defrost_electric_w", extra.shape(), &[slots, points])?;
        }
        let count = args.operating_count;
        let signed_points = i64::try_from(points).expect("a length fits 64 bits");
        if count.len() != slots || count.iter().any(|&n| n < 0 || n > signed_points) {
            return Err(Error::value(
                "operating_count needs one value in 0 ... points per slot.",
            ));
        }
        let mut blocked = args.blocked.unwrap_or_else(|| vec![false; slots]);
        if blocked.len() != slots {
            return Err(Error::value("blocked needs one value per slot."));
        }
        for (flag, &n) in blocked.iter_mut().zip(&count) {
            *flag = *flag || n == 0;
        }
        for (slot, &n) in count.iter().enumerate() {
            let n = usize::try_from(n).expect("checked to be in 0 ... points");
            let heat = |point: usize| args.operating_heat_w[[slot, point]];
            let descends = (1..n).any(|point| heat(point) - heat(point - 1) < 0.0);
            if descends || (0..n).any(|point| heat(point) < 0.0) {
                return Err(Error::value(
                    "Operating points must ascend in heat and be nonnegative.",
                ));
            }
        }
        if args
            .capacity_wh_per_k
            .iter()
            .any(|&capacity| capacity <= 0.0)
        {
            return Err(Error::value("capacity_wh_per_k must be positive."));
        }
        // Python: `not max_electric_power_w >= 0.0`, which is also true for a NaN.
        let limit_is_valid = args.max_electric_power_w >= 0.0;
        if !limit_is_valid {
            return Err(Error::value(
                "max_electric_power_w must not be negative (inf = no limit).",
            ));
        }
        if args.slot_hours.iter().any(|&hours| hours <= 0.0) {
            return Err(Error::value("slot_hours must be positive."));
        }
        Ok(Self {
            initial_temperature_c: args.initial_temperature_c,
            dynamics_a: args.dynamics_a,
            dynamics_b: args.dynamics_b,
            dynamics_e: args.dynamics_e,
            outdoor_c: args.outdoor_c,
            slot_hours: args.slot_hours,
            comfort_min_c: args.comfort_min_c,
            comfort_max_c: args.comfort_max_c,
            operating_heat_w: args.operating_heat_w,
            operating_electric_w: args.operating_electric_w,
            operating_count: count,
            capacity_wh_per_k: args.capacity_wh_per_k,
            reference_temperature_c: args.reference_temperature_c,
            protection_min_c,
            blocked,
            fixed_power_w,
            initial_running: args.initial_running,
            running_auxiliary_power_w: args.running_auxiliary_power_w,
            startup_energy_wh: args.startup_energy_wh,
            startup_warmup_s: args.startup_warmup_s,
            max_electric_power_w: args.max_electric_power_w,
            reference_heat_w: args.reference_heat_w,
            under_weight,
            name: args.name,
            defrost_rate_per_hour: args.defrost_rate_per_hour,
            defrost_electric_w: args.defrost_electric_w,
            defrost_flags: args.defrost_flags,
            validated: Validated,
        })
    }

    /// Returns the number of temperature states (2 or 3).
    #[must_use]
    pub fn states(&self) -> usize {
        self.initial_temperature_c.len()
    }

    /// Returns whether the shortfall below the comfort minimum is weighted by tier and
    /// slot.
    #[must_use]
    pub fn tiered(&self) -> bool {
        self.under_weight
            .as_slice()
            .iter()
            .any(|&weight| weight != 1.0)
    }

    /// Returns the number of slots of the horizon.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.outdoor_c.len()
    }

    /// Returns the flat arrays of the compiled functions.
    #[must_use]
    pub fn arrays(&self) -> ThermalArrays<'_> {
        // Shows that the value went through `new`.
        let Validated = self.validated;
        ThermalArrays {
            a: &self.dynamics_a,
            b: &self.dynamics_b,
            e: &self.dynamics_e,
            outdoor: &self.outdoor_c,
            hours: &self.slot_hours,
            op_heat: &self.operating_heat_w,
            op_electric: &self.operating_electric_w,
            op_count: &self.operating_count,
            fixed_w: &self.fixed_power_w,
            scalars: [
                self.running_auxiliary_power_w,
                self.startup_energy_wh,
                self.startup_warmup_s,
                self.max_electric_power_w,
            ],
        }
    }

    /// Returns the number of operating points of a slot as an index type.
    fn count(&self, slot: usize) -> usize {
        usize::try_from(self.operating_count[slot]).expect("validated to be in 0 ... points")
    }

    /// Returns the first operating point's heat and the highest heat of a slot \[W\].
    ///
    /// `None` where the heat pump must not run. The heat between 0 and the first point is
    /// allowed too (time sharing); the first point is where the table starts.
    #[must_use]
    pub fn heat_range_w(&self, slot: usize) -> Option<(f64, f64)> {
        if self.blocked[slot] {
            return None;
        }
        let count = self.count(slot);
        Some((
            self.operating_heat_w[[slot, 0]],
            self.operating_heat_w[[slot, count - 1]],
        ))
    }

    /// Returns the highest heat of every slot \[W\]; 0 where the heat pump must not run.
    #[must_use]
    pub fn heat_limit_w(&self) -> Vec<f64> {
        let mut top = vec![0.0; self.slots()];
        for (slot, limit) in top.iter_mut().enumerate() {
            let count = self.count(slot);
            if count > 0 && !self.blocked[slot] {
                *limit = self.operating_heat_w[[slot, count - 1]];
            }
        }
        top
    }

    /// Returns the expected defrosts of a slot at a planned heat; `None` without
    /// `frost_physics`.
    ///
    /// The result is `(rate, extra_w, probability)`: defrosts per run hour at the planned
    /// operating point (below the first point the compressor runs that point for part of
    /// the slot; without heat the rate of the first point), the slot mean of the
    /// electricity they add \[W\], and the probability of at least one defrost in the slot,
    /// `1 - exp(-rate * run share * hours)`.
    ///
    /// # Errors
    ///
    /// `OverflowError` ("math range error") if the exponential overflows, which needs a
    /// negative rate.
    pub fn defrost_at(&self, slot: usize, heat_w: f64) -> Result<Option<(f64, f64, f64)>, Error> {
        let (Some(all_rates), Some(all_extras)) =
            (&self.defrost_rate_per_hour, &self.defrost_electric_w)
        else {
            return Ok(None);
        };
        let count = self.count(slot);
        if count == 0 {
            return Ok(Some((0.0, 0.0, 0.0)));
        }
        let row = |array: &NdArray<f64>| -> Vec<f64> {
            (0..count).map(|point| array[[slot, point]]).collect()
        };
        let heat = row(&self.operating_heat_w);
        let rates = row(all_rates);
        let extras = row(all_extras);
        let first = py::max(heat[0], RUN_TOLERANCE_W);
        let running = !self.blocked[slot];
        if !running || !heat_w.is_finite() || heat_w <= RUN_TOLERANCE_W {
            return Ok(Some((rates[0], 0.0, 0.0)));
        }
        // `first` is at least the tolerance or NaN: the division cannot raise.
        let share = py::min(heat_w / first, 1.0);
        let (rate, extra) = if heat_w < first {
            (rates[0], extras[0] * share)
        } else {
            (
                np::interp(heat_w, &heat, &rates),
                np::interp(heat_w, &heat, &extras),
            )
        };
        let exponent = -rate * share * self.slot_hours[slot];
        let decay = exponent.exp();
        if decay.is_infinite() && exponent.is_finite() {
            return Err(Error::Overflow("math range error".to_owned()));
        }
        Ok(Some((rate, extra, 1.0 - decay)))
    }

    /// Returns per slot whether the heat is not finite or above the operating table.
    ///
    /// # Panics
    ///
    /// If `heat_w` does not have one value per slot, or the operating table has no column
    /// (Python raises `IndexError` then).
    #[must_use]
    pub fn unsupported_heat(&self, heat_w: &[f64]) -> Vec<bool> {
        assert!(
            heat_w.len() == self.slots(),
            "the heat plan has {} values, the device {} slots",
            heat_w.len(),
            self.slots()
        );
        heat_w
            .iter()
            .enumerate()
            .map(|(slot, &heat)| {
                let count = self.count(slot);
                // last = max(count - 1, 0); top = heat[slot, last] * (count > 0)
                let last = self.operating_heat_w[[slot, count.saturating_sub(1)]];
                let top = last * if count > 0 { 1.0 } else { 0.0 };
                !heat.is_finite() || heat > top + RUN_TOLERANCE_W
            })
            .collect()
    }
}

/// Returns the compressor electric power at `heat_w` \[W\]; -1 where the heat is
/// unsupported.
///
/// The table of the slot is interpolated linearly; below its first point the chord from
/// (0 W, 0 W) to that point applies (time sharing). There is no extrapolation above the
/// last point: a heat beyond it (beyond the tolerance) is unsupported, and so is any heat
/// in a slot without operating points.
///
/// # Panics
///
/// If the count of the slot is outside the table. The compiled reference does not check
/// that.
#[must_use]
pub fn base_electric_w(
    op_heat: &NdArray<f64>,
    op_electric: &NdArray<f64>,
    op_count: &[i64],
    slot: usize,
    heat_w: f64,
) -> f64 {
    if heat_w <= RUN_TOLERANCE_W {
        return 0.0;
    }
    let count = op_count[slot];
    if count == 0 {
        return -1.0;
    }
    let points = op_heat.shape()[1];
    let last_point = wrapped_index(count - 1, points);
    let first = op_heat[[slot, 0]];
    let last = op_heat[[slot, last_point]];
    if heat_w > last + RUN_TOLERANCE_W {
        return -1.0;
    }
    if heat_w < first {
        // `first` is above the heat, which is above the tolerance: not 0.
        return op_electric[[slot, 0]] * heat_w / first;
    }
    if heat_w <= first {
        return op_electric[[slot, 0]];
    }
    if heat_w >= last {
        return op_electric[[slot, last_point]];
    }
    for point in 1..usize::try_from(count).unwrap_or(0) {
        let upper = op_heat[[slot, point]];
        if heat_w <= upper {
            let lower = op_heat[[slot, point - 1]];
            if upper == lower {
                return op_electric[[slot, point]];
            }
            let weight = (heat_w - lower) / (upper - lower);
            return op_electric[[slot, point - 1]]
                + weight * (op_electric[[slot, point]] - op_electric[[slot, point - 1]]);
        }
    }
    op_electric[[slot, last_point]]
}

/// Returns the run time `min(heat / first point, 1)` of a slot, 0 where it cannot run
/// (0 ... 1).
#[must_use]
pub fn heat_share(data: &ThermalArrays<'_>, slot: usize, heat_w: f64) -> f64 {
    if data.op_count[slot] == 0 || heat_w <= RUN_TOLERANCE_W {
        return 0.0;
    }
    // The divisor is at least the tolerance or NaN.
    py::min(
        heat_w / py::max(data.op_heat[[slot, 0]], RUN_TOLERANCE_W),
        1.0,
    )
}

/// Returns the electric energy of a slot \[Wh\] and whether the heat is supported.
///
/// - `data`: arrays of the device.
/// - `slot`: slot index.
/// - `heat_w`: delivered heat during the slot \[W\].
/// - `previous_share`: run time of the slot before (1 if the heat pump was running before
///   slot 0, else 0); the ramp `max(0, share - previous_share)` carries the start energy.
///
/// `supported` is false where the heat lies outside the operating table of the slot (the
/// energy is then that of zero heat).
#[must_use]
pub fn thermal_electric_wh(
    data: &ThermalArrays<'_>,
    slot: usize,
    heat_w: f64,
    previous_share: f64,
) -> (f64, bool) {
    let mut base = base_electric_w(data.op_heat, data.op_electric, data.op_count, slot, heat_w);
    let supported = base >= 0.0;
    if !supported {
        base = 0.0;
    }
    let scalars = &data.scalars;
    let share = if supported {
        heat_share(data, slot, heat_w)
    } else {
        0.0
    };
    let power = base + data.fixed_w[slot] + scalars[S_AUXILIARY_W] * share;
    let mut energy = power * data.hours[slot];
    let ramp = py::max(share - previous_share, 0.0);
    // The compressor starts at its first operating point.
    let start_w = data.op_electric[[slot, 0]];
    energy += ramp * (scalars[S_STARTUP_WH] + scalars[S_WARMUP_S] / 3600.0 * start_w);
    (energy, supported)
}

/// Returns whether the electricity of a running slot stays within the power limit.
///
/// - `heat_w`: delivered heat during the slot \[W\]; a slot without heat is not checked
///   (standby alone cannot be avoided).
/// - `energy_wh`: electric energy of the slot \[Wh\] as [`thermal_electric_wh`] returns it,
///   the energy of a start included.
#[must_use]
pub fn electric_within_limit(
    data: &ThermalArrays<'_>,
    slot: usize,
    heat_w: f64,
    energy_wh: f64,
) -> bool {
    if heat_w <= RUN_TOLERANCE_W {
        return true;
    }
    let hours = data.hours[slot];
    energy_wh <= (data.scalars[S_LIMIT_W] + ELECTRIC_LIMIT_TOLERANCE_W) * hours
}

/// Advances one slot: writes the next temperatures, returns its electricity.
///
/// - `temperature`: temperatures at the start of the slot.
/// - `heat_w`: delivered heat during the slot \[W\].
/// - `previous_share`: run share of the slot before.
/// - `out_temperature`: result, temperatures at the end of the slot.
///
/// Returns `(electric_wh, supported)` as [`thermal_electric_wh`].
pub fn thermal_step(
    data: &ThermalArrays<'_>,
    slot: usize,
    temperature: &[f64],
    heat_w: f64,
    previous_share: f64,
    out_temperature: &mut [f64],
) -> (f64, bool) {
    let outdoor = data.outdoor[slot];
    let states = temperature.len();
    for (i, out) in out_temperature.iter_mut().enumerate().take(states) {
        let mut value = data.b[[slot, i]] * heat_w + data.e[[slot, i]] * outdoor;
        for (j, &state) in temperature.iter().enumerate() {
            value += data.a[[slot, i, j]] * state;
        }
        *out = value;
    }
    thermal_electric_wh(data, slot, heat_w, previous_share)
}

/// Simulates the slots `start_slot ... slots - 1` of a heat plan.
///
/// - `start_slot`: first simulated slot.
/// - `temperature0`: temperatures at the start of `start_slot`.
/// - `previous_share`: run share of the slot before `start_slot`.
/// - `heat_w`: heat power per slot of the whole horizon \[W\].
/// - `temperatures`: result `(slots - start_slot + 1, n)`, temperatures at the start of
///   each simulated slot and after the last one.
/// - `electric_wh`: result `(slots - start_slot,)`, electric energy per slot \[Wh\].
/// - `share`: result `(slots - start_slot,)`, run share of each simulated slot.
///
/// Returns 0, or the 1-based slot whose heat is outside the operating table.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn run_thermal(
    data: &ThermalArrays<'_>,
    start_slot: usize,
    temperature0: &[f64],
    previous_share: f64,
    heat_w: &[f64],
    temperatures: &mut NdArray<f64>,
    electric_wh: &mut [f64],
    share: &mut [f64],
) -> usize {
    let slots = heat_w.len();
    let states = temperature0.len();
    for (i, &value) in temperature0.iter().enumerate() {
        temperatures[[0, i]] = value;
    }
    let mut status = STATUS_OK;
    let mut previous = previous_share;
    let mut current = vec![0.0; states];
    let mut following = vec![0.0; states];
    for (slot, &heat) in heat_w.iter().enumerate().take(slots).skip(start_slot) {
        let index = slot - start_slot;
        for (i, value) in current.iter_mut().enumerate() {
            *value = temperatures[[index, i]];
        }
        let (energy, supported) =
            thermal_step(data, slot, &current, heat, previous, &mut following);
        if !supported && status == STATUS_OK {
            status = slot + 1;
        }
        for (i, &value) in following.iter().enumerate() {
            temperatures[[index + 1, i]] = value;
        }
        electric_wh[index] = energy;
        previous = heat_share(data, slot, heat);
        share[index] = previous;
    }
    status
}

/// Measures the violation of the room temperature bands in Kelvin hours.
///
/// The room temperature at the start of slot `j` (`j` > `start_slot`, up to the end of the
/// horizon) is held against the bounds of slot `j` (those of the last slot for the final
/// one); the violation counts for the hours of the slot before. The temperature at the
/// start of the simulated part is given, not decided, and does not count.
///
/// - `temperatures`: `(slots - start_slot + 1, n)` as written by [`run_thermal`].
/// - `start_slot`: first simulated slot.
/// - `comfort_min`, `comfort_max`, `protection_min`: bounds per slot.
/// - `hours`: hours of each slot.
/// - `under_weight`: `(slots, 3)` weight per tier of the shortfall and slot.
/// - `out`: result `(3,)`: weighted Kelvin hours below the comfort minimum, above the
///   comfort maximum, below the protection minimum.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn comfort_hours(
    temperatures: &NdArray<f64>,
    start_slot: usize,
    comfort_min: &[f64],
    comfort_max: &[f64],
    protection_min: &[f64],
    hours: &[f64],
    under_weight: &NdArray<f64>,
    out: &mut [f64],
) {
    let slots = comfort_min.len();
    let mut under = 0.0;
    let mut over = 0.0;
    let mut protection = 0.0;
    for index in 1..temperatures.shape()[0] {
        let slot = start_slot + index;
        let band = if slot < slots { slot } else { slots - 1 };
        let room = temperatures[[index, 0]];
        let weight = hours[start_slot + index - 1];
        if room < comfort_min[band] {
            let first = py::min(comfort_min[band] - room, UNDER_TIER_WIDTHS_K[0]);
            let second = py::min(comfort_min[band] - room - first, UNDER_TIER_WIDTHS_K[1]);
            let third = comfort_min[band] - room - first - second;
            under += (under_weight[[band, 0]] * first
                + under_weight[[band, 1]] * second
                + under_weight[[band, 2]] * third)
                * weight;
        }
        if room > comfort_max[band] {
            over += (room - comfort_max[band]) * weight;
        }
        if room < protection_min[band] {
            protection += (protection_min[band] - room) * weight;
        }
    }
    out[0] = under;
    out[1] = over;
    out[2] = protection;
}

/// Returns the largest heat up to `heat_w` whose slot stays within the electric power
/// limit.
///
/// The electricity of the slot (the energy of the start included) does not fall with the
/// heat, so the largest heat that fits is found by bisection between 0 (always fits) and
/// `heat_w`. The energy budget `electric_budget_wh` accounts for power available to the
/// source from the grid; the Python default is `inf`.
#[must_use]
pub fn fit_electric_limit(
    unit: &ThermalParams,
    slot: usize,
    heat_w: f64,
    previous_share: f64,
    electric_budget_wh: f64,
) -> f64 {
    let data = unit.arrays();
    let fits = |heat: f64| -> bool {
        let (energy, _) = thermal_electric_wh(&data, slot, heat, previous_share);
        heat <= RUN_TOLERANCE_W
            || (energy <= electric_budget_wh && electric_within_limit(&data, slot, heat, energy))
    };
    if fits(heat_w) {
        return heat_w;
    }
    let mut low = 0.0;
    let mut high = heat_w;
    for _ in 0..60 {
        let middle = 0.5 * (low + high);
        if fits(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Returns a heat plan cut back to what the device can do.
///
/// The heat of every slot lies in 0 ... highest heat of the slot (0 where the heat pump
/// must not run), and the electricity of a running slot, the energy of its start included,
/// stays within the electric power limit; slots are cut in time order since the start
/// energy depends on the run share before. Heat that is already allowed stays as it is.
///
/// # Panics
///
/// If `heat_w` does not have one value per slot.
#[must_use]
pub fn clip_heat_plan(unit: &ThermalParams, heat_w: &[f64]) -> Vec<f64> {
    assert!(
        heat_w.len() == unit.slots(),
        "the heat plan has {} values, the device {} slots",
        heat_w.len(),
        unit.slots()
    );
    let limit = unit.heat_limit_w();
    let mut result: Vec<f64> = heat_w
        .iter()
        .zip(&limit)
        .map(|(&heat, &top)| np::clip(heat, 0.0, top))
        .collect();
    for heat in &mut result {
        if *heat <= RUN_TOLERANCE_W {
            *heat = 0.0;
        }
    }
    let data = unit.arrays();
    let mut previous = if unit.initial_running { 1.0 } else { 0.0 };
    for (slot, heat) in result.iter_mut().enumerate() {
        if *heat > 0.0 {
            *heat = fit_electric_limit(unit, slot, *heat, previous, f64::INFINITY);
            if *heat <= RUN_TOLERANCE_W {
                *heat = 0.0;
            }
        }
        previous = heat_share(&data, slot, *heat);
    }
    result
}
