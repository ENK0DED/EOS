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
use eos_numeric::unchecked::{Predecessor, Unchecked, UncheckedMut};
use eos_numeric::{NdArray, njit, np, py};

use crate::error::{Error, compiled_ints, numpy_index, signed};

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
    /// Heat expected after the horizon.
    pub expected_heat_w: f64,
    /// Heat expected in each slot; `None` for `expected_heat_w` in every slot.
    pub expected_slot_heat_w: Option<Vec<f64>>,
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
    /// before, no auxiliaries and no start energy, no electric limit, no reference heat
    /// and no expected heat, weights of 1, the name `heat_pump`, no defrost data.
    ///
    /// The constructor of `thermal.py:ThermalParams`, before its validation.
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
            expected_heat_w: 0.0,
            expected_slot_heat_w: None,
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
/// [`ThermalParams::new`] only and, like the frozen Python dataclass, cannot be changed:
/// the fields are read through the methods of their names. (In Python the values of the
/// arrays can still be overwritten in place; that is not possible here.)
#[derive(Debug, Clone)]
pub struct ThermalParams {
    /// Temperatures at slot 0, room first, then building mass, then the air node
    /// (`n` = 2 or 3).
    initial_temperature_c: Vec<f64>,
    /// `(slots, n, n)` transition matrices.
    dynamics_a: NdArray<f64>,
    /// `(slots, n)` effect of 1 W of delivered heat \[K/W\] over the slot.
    dynamics_b: NdArray<f64>,
    /// `(slots, n)` effect of the outdoor temperature.
    dynamics_e: NdArray<f64>,
    /// Outdoor temperature per slot \[°C\].
    outdoor_c: Vec<f64>,
    /// Hours covered by each slot (slot 0 may be shorter) \[h\].
    slot_hours: Vec<f64>,
    /// Lower room temperature bound per slot \[°C\]; the room temperature at the start of a
    /// slot is held against the bound of that slot, the final one against the last slot's.
    comfort_min_c: Vec<f64>,
    /// Upper room temperature bound per slot \[°C\].
    comfort_max_c: Vec<f64>,
    /// `(slots, points)` heat of the operating points, ascending in a row, padded with the
    /// last value; the heat between 0 and the first point is time sharing.
    operating_heat_w: NdArray<f64>,
    /// `(slots, points)` compressor electric power at those heats \[W\].
    operating_electric_w: NdArray<f64>,
    /// Number of operating points per slot; 0 = the heat pump cannot run.
    operating_count: Vec<i64>,
    /// Heat capacity of each state \[Wh/K\] (converts temperature differences into stored
    /// heat).
    capacity_wh_per_k: Vec<f64>,
    /// Temperatures the building should have at the end of the horizon; the end value of
    /// the stored heat is measured against it.
    reference_temperature_c: Vec<f64>,
    /// Protection minimum of the room temperature per slot \[°C\] (damp or frost protection,
    /// below the comfort minimum); `-inf` for none.
    protection_min_c: Vec<f64>,
    /// True where the heat pump must not run (barred by the user or the grid operator,
    /// outside the operating range, or without operating points).
    blocked: Vec<bool>,
    /// Electric power in every slot independent of the heat: standby and circulation \[W\].
    fixed_power_w: Vec<f64>,
    /// Whether the heat pump was running before slot 0: the run share before slot 0 is 1 if
    /// so, else 0 (decides the start energy of the first slot).
    initial_running: bool,
    /// Additional electric power at the run share 1 \[W\]; it scales with the share.
    running_auxiliary_power_w: f64,
    /// Energy of one full start (ramp 1) \[Wh\].
    startup_energy_wh: f64,
    /// Warm-up time of a full start at the compressor power of the slot \[s\].
    startup_warmup_s: f64,
    /// Electric power the heat source may draw in a running slot \[W\]: the electricity of
    /// the slot (compressor, standby, circulation, auxiliaries and the energy of the start)
    /// divided by its hours. `inf` = no limit.
    max_electric_power_w: f64,
    /// Heat that holds the reference state \[W\]; the end value is only active where this
    /// is positive (a heating load exists).
    reference_heat_w: f64,
    /// Heat expected after the horizon \[W\]: holds the mean target room temperature of the
    /// last 24 hours at their mean outdoor temperature.
    expected_heat_w: f64,
    /// Heat expected in each slot of the horizon \[W\]: holds the mean target room temperature
    /// of the 24 hours around the slot at their mean outdoor temperature. `None` =
    /// `expected_heat_w` in every slot.
    expected_slot_heat_w: Option<Vec<f64>>,
    /// `(slots, 3)` weight of a Kelvin hour below the comfort minimum per tier of the
    /// shortfall ([`UNDER_TIER_WIDTHS_K`]) and slot, relative to the comfort price.
    under_weight: NdArray<f64>,
    /// Name of the device.
    name: String,
    /// `(slots, points)` expected defrosts per run hour at each operating point (defrost
    /// mode `frost_physics`); `None` without it. Output only.
    defrost_rate_per_hour: Option<NdArray<f64>>,
    /// `(slots, points)` part of `operating_electric_w` that the defrosts add at each
    /// point \[W\]; `None` without `frost_physics`.
    defrost_electric_w: Option<NdArray<f64>>,
    /// Quality flags of the defrost correction (why it was skipped, if so).
    defrost_flags: Vec<String>,
    /// Keeps the type from being built without the validation.
    validated: Validated,
}

/// The fields of `thermal.py:ThermalParams`, each under its name. They are read only: the
/// functions of this module rely on the shapes and counts that [`ThermalParams::new`] has
/// checked, as the reference relies on its frozen dataclass.
impl ThermalParams {
    /// Temperatures at slot 0, room first, then building mass, then the air node
    /// (`n` = 2 or 3).
    #[must_use]
    pub fn initial_temperature_c(&self) -> &[f64] {
        &self.initial_temperature_c
    }

    /// `(slots, n, n)` transition matrices.
    #[must_use]
    pub fn dynamics_a(&self) -> &NdArray<f64> {
        &self.dynamics_a
    }

    /// `(slots, n)` effect of 1 W of delivered heat \[K/W\] over the slot.
    #[must_use]
    pub fn dynamics_b(&self) -> &NdArray<f64> {
        &self.dynamics_b
    }

    /// `(slots, n)` effect of the outdoor temperature.
    #[must_use]
    pub fn dynamics_e(&self) -> &NdArray<f64> {
        &self.dynamics_e
    }

    /// Outdoor temperature per slot \[°C\].
    #[must_use]
    pub fn outdoor_c(&self) -> &[f64] {
        &self.outdoor_c
    }

    /// Hours covered by each slot (slot 0 may be shorter) \[h\].
    #[must_use]
    pub fn slot_hours(&self) -> &[f64] {
        &self.slot_hours
    }

    /// Lower room temperature bound per slot \[°C\]; the room temperature at the start of a
    /// slot is held against the bound of that slot, the final one against the last slot's.
    #[must_use]
    pub fn comfort_min_c(&self) -> &[f64] {
        &self.comfort_min_c
    }

    /// Upper room temperature bound per slot \[°C\].
    #[must_use]
    pub fn comfort_max_c(&self) -> &[f64] {
        &self.comfort_max_c
    }

    /// `(slots, points)` heat of the operating points, ascending in a row, padded with the
    /// last value; the heat between 0 and the first point is time sharing.
    #[must_use]
    pub fn operating_heat_w(&self) -> &NdArray<f64> {
        &self.operating_heat_w
    }

    /// `(slots, points)` compressor electric power at those heats \[W\].
    #[must_use]
    pub fn operating_electric_w(&self) -> &NdArray<f64> {
        &self.operating_electric_w
    }

    /// Number of operating points per slot; 0 = the heat pump cannot run.
    #[must_use]
    pub fn operating_count(&self) -> &[i64] {
        &self.operating_count
    }

    /// Heat capacity of each state \[Wh/K\] (converts temperature differences into stored
    /// heat).
    #[must_use]
    pub fn capacity_wh_per_k(&self) -> &[f64] {
        &self.capacity_wh_per_k
    }

    /// Temperatures the building should have at the end of the horizon; the end value of
    /// the stored heat is measured against it.
    #[must_use]
    pub fn reference_temperature_c(&self) -> &[f64] {
        &self.reference_temperature_c
    }

    /// Protection minimum of the room temperature per slot \[°C\] (damp or frost protection,
    /// below the comfort minimum); `-inf` for none.
    #[must_use]
    pub fn protection_min_c(&self) -> &[f64] {
        &self.protection_min_c
    }

    /// True where the heat pump must not run (barred by the user or the grid operator,
    /// outside the operating range, or without operating points).
    #[must_use]
    pub fn blocked(&self) -> &[bool] {
        &self.blocked
    }

    /// Electric power in every slot independent of the heat: standby and circulation \[W\].
    #[must_use]
    pub fn fixed_power_w(&self) -> &[f64] {
        &self.fixed_power_w
    }

    /// Whether the heat pump was running before slot 0: the run share before slot 0 is 1 if
    /// so, else 0 (decides the start energy of the first slot).
    #[must_use]
    pub fn initial_running(&self) -> bool {
        self.initial_running
    }

    /// Additional electric power at the run share 1 \[W\]; it scales with the share.
    #[must_use]
    pub fn running_auxiliary_power_w(&self) -> f64 {
        self.running_auxiliary_power_w
    }

    /// Energy of one full start (ramp 1) \[Wh\].
    #[must_use]
    pub fn startup_energy_wh(&self) -> f64 {
        self.startup_energy_wh
    }

    /// Warm-up time of a full start at the compressor power of the slot \[s\].
    #[must_use]
    pub fn startup_warmup_s(&self) -> f64 {
        self.startup_warmup_s
    }

    /// Electric power the heat source may draw in a running slot \[W\]: the electricity of
    /// the slot (compressor, standby, circulation, auxiliaries and the energy of the start)
    /// divided by its hours. `inf` = no limit.
    #[must_use]
    pub fn max_electric_power_w(&self) -> f64 {
        self.max_electric_power_w
    }

    /// Heat that holds the reference state \[W\]; the end value is only active where this
    /// is positive (a heating load exists).
    #[must_use]
    pub fn reference_heat_w(&self) -> f64 {
        self.reference_heat_w
    }

    /// Heat expected after the horizon \[W\]: holds the mean target room temperature of the
    /// last 24 hours at their mean outdoor temperature.
    #[must_use]
    pub fn expected_heat_w(&self) -> f64 {
        self.expected_heat_w
    }

    /// Heat expected in each slot of the horizon \[W\]: holds the mean target room temperature
    /// of the 24 hours around the slot at their mean outdoor temperature. `None` =
    /// `expected_heat_w` in every slot.
    #[must_use]
    pub fn expected_slot_heat_w(&self) -> Option<&[f64]> {
        self.expected_slot_heat_w.as_deref()
    }

    /// `(slots, 3)` weight of a Kelvin hour below the comfort minimum per tier of the
    /// shortfall ([`UNDER_TIER_WIDTHS_K`]) and slot, relative to the comfort price.
    #[must_use]
    pub fn under_weight(&self) -> &NdArray<f64> {
        &self.under_weight
    }

    /// Name of the device.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `(slots, points)` expected defrosts per run hour at each operating point (defrost
    /// mode `frost_physics`); `None` without it. Output only.
    #[must_use]
    pub fn defrost_rate_per_hour(&self) -> Option<&NdArray<f64>> {
        self.defrost_rate_per_hour.as_ref()
    }

    /// `(slots, points)` part of `operating_electric_w` that the defrosts add at each
    /// point \[W\]; `None` without `frost_physics`.
    #[must_use]
    pub fn defrost_electric_w(&self) -> Option<&NdArray<f64>> {
        self.defrost_electric_w.as_ref()
    }

    /// Quality flags of the defrost correction (why it was skipped, if so).
    #[must_use]
    pub fn defrost_flags(&self) -> &[String] {
        &self.defrost_flags
    }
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
    /// Validates the shapes and values of the arguments.
    ///
    /// Port of `thermal.py:ThermalParams.__post_init__`.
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
        if let Some(heat) = &args.expected_slot_heat_w {
            check_shape("expected_slot_heat_w", &[heat.len()], &[slots])?;
        }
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
            expected_heat_w: args.expected_heat_w,
            expected_slot_heat_w: args.expected_slot_heat_w,
            under_weight,
            name: args.name,
            defrost_rate_per_hour: args.defrost_rate_per_hour,
            defrost_electric_w: args.defrost_electric_w,
            defrost_flags: args.defrost_flags,
            validated: Validated,
        })
    }

    /// Returns the number of temperature states (2 or 3).
    ///
    /// Port of `thermal.py:ThermalParams.states`.
    #[must_use]
    pub fn states(&self) -> usize {
        self.initial_temperature_c.len()
    }

    /// Returns the device with other weights of the shortfall tiers:
    /// `dataclasses.replace(params, under_weight=under_weight)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for weights that are not of the shape `(slots, 3)`.
    pub fn with_under_weight(mut self, under_weight: NdArray<f64>) -> Result<Self, Error> {
        check_shape("under_weight", under_weight.shape(), &[self.slots(), 3])?;
        self.under_weight = under_weight;
        Ok(self)
    }

    /// Returns whether the shortfall below the comfort minimum is weighted by tier and
    /// slot.
    ///
    /// Port of `thermal.py:ThermalParams.tiered`.
    #[must_use]
    pub fn tiered(&self) -> bool {
        self.under_weight
            .as_slice()
            .iter()
            .any(|&weight| weight != 1.0)
    }

    /// Returns the number of slots of the horizon.
    ///
    /// Port of `thermal.py:ThermalParams.slots`.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.outdoor_c.len()
    }

    /// Returns the flat arrays of the compiled functions.
    ///
    /// Port of `thermal.py:ThermalParams.arrays`. The reference builds the tuple once and
    /// keeps it; here the arrays are borrowed from the fields on every call.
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

    /// Returns the number of operating points of a slot, which is inside the horizon.
    fn count(&self, slot: usize) -> usize {
        usize::try_from(self.operating_count[slot]).expect("validated to be in 0 ... points")
    }

    /// Returns the first operating point's heat and the highest heat of a slot \[W\].
    ///
    /// Port of `thermal.py:ThermalParams.heat_range_w`.
    ///
    /// `None` where the heat pump must not run. The heat between 0 and the first point is
    /// allowed too (time sharing); the first point is where the table starts.
    ///
    /// # Errors
    ///
    /// `IndexError` of numpy for a slot outside the horizon ("index 3 is out of bounds for
    /// axis 0 with size 1").
    pub fn heat_range_w(&self, slot: usize) -> Result<Option<(f64, f64)>, Error> {
        let slot = numpy_index(slot, self.slots(), 0)?;
        if self.blocked[slot] {
            return Ok(None);
        }
        // Not blocked: the slot has at least one operating point.
        let count = self.count(slot);
        Ok(Some((
            self.operating_heat_w[[slot, 0]],
            self.operating_heat_w[[slot, count - 1]],
        )))
    }

    /// Returns the highest heat of every slot \[W\]; 0 where the heat pump must not run.
    ///
    /// Port of `thermal.py:ThermalParams.heat_limit_w`.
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
    /// Port of `thermal.py:ThermalParams.defrost_at`.
    ///
    /// The result is `(rate, extra_w, probability)`: defrosts per run hour at the planned
    /// operating point (below the first point the compressor runs that point for part of
    /// the slot; without heat the rate of the first point), the slot mean of the
    /// electricity they add \[W\], and the probability of at least one defrost in the slot,
    /// `1 - exp(-rate * run share * hours)`.
    ///
    /// The heats of the operating points may hold a NaN (the validation lets it pass): the
    /// interpolation is then that of `np.interp` for such points, see
    /// [`eos_numeric::np::interp_array`].
    ///
    /// # Errors
    ///
    /// `OverflowError` ("math range error") if the exponential overflows, which needs a
    /// negative rate. `IndexError` of numpy for a slot outside the horizon (with
    /// `frost_physics` only: without it the slot is not looked at).
    pub fn defrost_at(&self, slot: usize, heat_w: f64) -> Result<Option<(f64, f64, f64)>, Error> {
        let (Some(all_rates), Some(all_extras)) =
            (&self.defrost_rate_per_hour, &self.defrost_electric_w)
        else {
            return Ok(None);
        };
        let slot = numpy_index(slot, self.slots(), 0)?;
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
                np::try_interp(heat_w, &heat, &rates)?,
                np::try_interp(heat_w, &heat, &extras)?,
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
    /// Port of `thermal.py:ThermalParams.unsupported_heat`.
    ///
    /// The comparison is numpy's, with its broadcasting: a plan of one value counts for
    /// every slot, and for a device of one slot the result has one value per value of the
    /// plan.
    ///
    /// # Errors
    ///
    /// `ValueError` of numpy for a plan of another length ("operands could not be broadcast
    /// together with shapes (3,) (2,) ", with the blank at the end). `IndexError` of numpy
    /// for an operating table without a column ("index 0 is out of bounds for axis 1 with
    /// size 0"), unless the device has no slot.
    pub fn unsupported_heat(&self, heat_w: &[f64]) -> Result<Vec<bool>, Error> {
        let slots = self.slots();
        // last = np.maximum(count - 1, 0); top = heat[arange(slots), last] * (count > 0)
        if slots > 0 && self.operating_heat_w.shape()[1] == 0 {
            return Err(Error::Index(
                "index 0 is out of bounds for axis 1 with size 0".to_owned(),
            ));
        }
        let top: Vec<f64> = (0..slots)
            .map(|slot| {
                let count = self.count(slot);
                let last = self.operating_heat_w[[slot, count.saturating_sub(1)]];
                last * if count > 0 { 1.0 } else { 0.0 }
            })
            .collect();
        let length = broadcast_length(&[Some(heat_w.len()), Some(slots)])?;
        Ok((0..length)
            .map(|position| {
                let heat = heat_w[if heat_w.len() == 1 { 0 } else { position }];
                let top = top[if slots == 1 { 0 } else { position }];
                !heat.is_finite() || heat > top + RUN_TOLERANCE_W
            })
            .collect())
    }
}

/// Returns the length two or more one-dimensional operands of a numpy operation are
/// broadcast to; `None` is a scalar.
///
/// # Errors
///
/// `ValueError` of numpy if two lengths differ and neither is 1. The message lists the
/// shape of every operand, each followed by a blank.
fn broadcast_length(operands: &[Option<usize>]) -> Result<usize, Error> {
    let mut length = 1;
    for &operand in operands.iter().flatten() {
        if operand != 1 {
            if length != 1 && length != operand {
                let shapes: String = operands
                    .iter()
                    .map(|operand| match operand {
                        Some(length) => format!("({length},) "),
                        None => "() ".to_owned(),
                    })
                    .collect();
                return Err(Error::Value(format!(
                    "operands could not be broadcast together with shapes {shapes}"
                )));
            }
            length = operand;
        }
    }
    Ok(length)
}

/// Returns the compressor electric power at `heat_w` \[W\]; -1 where the heat is
/// unsupported.
///
/// Port of `thermal.py:base_electric_w`, compiled code.
///
/// The table of the slot is interpolated linearly; below its first point the chord from
/// (0 W, 0 W) to that point applies (time sharing). There is no extrapolation above the
/// last point: a heat beyond it (beyond the tolerance) is unsupported, and so is any heat
/// in a slot without operating points.
///
/// # Errors
///
/// See [`Error`]: a slot or a count outside the tables. The last point is read at
/// `count - 1` without a check: a count of 0 or less counts from the end of the row, and
/// so does a count of `i64::MIN`, whose `count - 1` does not fit 64 bits (the last column
/// of the row, see [`Predecessor`]). With that count the loop over the points does not end
/// at the count either (see [`njit::range`]): it takes the points of the row in their
/// order, like a count of the row's width.
pub fn base_electric_w(
    op_heat: &NdArray<f64>,
    op_electric: &NdArray<f64>,
    op_count: &[i64],
    slot: usize,
    heat_w: f64,
) -> Result<f64, Error> {
    let op_heat: Unchecked<'_, f64, 2> = Unchecked::of("op_heat", op_heat)?;
    let op_electric: Unchecked<'_, f64, 2> = Unchecked::of("op_electric", op_electric)?;
    compiled_ints(&[slot])?;
    let op_count = Unchecked::slice("op_count", op_count);
    if heat_w <= RUN_TOLERANCE_W {
        return Ok(0.0);
    }
    let count = op_count.get(slot)?;
    if count == 0 {
        return Ok(-1.0);
    }
    // `count - 1` as compiled code indexes with it, also for a count of `i64::MIN`.
    let last_point = Predecessor(count);
    let first = op_heat.get([slot, 0])?;
    let last = op_heat.get((slot, last_point))?;
    if heat_w > last + RUN_TOLERANCE_W {
        return Ok(-1.0);
    }
    if heat_w < first {
        // `first` is above the heat, which is above the tolerance: not 0.
        return Ok(op_electric.get([slot, 0])? * heat_w / first);
    }
    if heat_w <= first {
        return Ok(op_electric.get([slot, 0])?);
    }
    if heat_w >= last {
        return Ok(op_electric.get((slot, last_point))?);
    }
    // `range(1, count)` of compiled code: for a count of `i64::MIN` it does not end, and
    // the loop walks the row (and what follows it) until a point holds the heat.
    for point in njit::range(1, count) {
        let upper = op_heat.get((slot, point))?;
        if heat_w <= upper {
            let lower = op_heat.get((slot, point - 1))?;
            if upper == lower {
                // Not reached: an equal lower point has ended the loop one step before (or
                // was the first point, tested above), and a NaN is not equal to itself.
                return Ok(op_electric.get((slot, point))?);
            }
            let weight = (heat_w - lower) / (upper - lower);
            return Ok(op_electric.get((slot, point - 1))?
                + weight
                    * (op_electric.get((slot, point))? - op_electric.get((slot, point - 1))?));
        }
    }
    Ok(op_electric.get((slot, last_point))?)
}

/// The arrays of [`ThermalArrays`] as compiled code reads them.
///
/// numba fixes the number of dimensions of an array where a function indexes it, also in
/// the functions it calls, and not for a member of the `data` tuple that the function only
/// hands on or leaves alone. So each compiled function checks the arrays it reads
/// (measured for every array and 0 to 5 dimensions, numba 0.68.1):
///
/// - `heat_share`: the operating heat.
/// - `thermal_electric_wh`: the operating heat and the electric table.
/// - `electric_within_limit`: none.
/// - `thermal_step` and `run_thermal`: all of them.
struct ThermalViews<'a> {
    outdoor: Unchecked<'a, f64, 1>,
    hours: Unchecked<'a, f64, 1>,
    op_count: Unchecked<'a, i64, 1>,
    fixed_w: Unchecked<'a, f64, 1>,
}

impl<'a> ThermalViews<'a> {
    /// Returns the views of the one-dimensional arrays, which have their dimension by
    /// their type.
    fn of(data: &ThermalArrays<'a>) -> Self {
        Self {
            outdoor: Unchecked::slice("data[D_OUTDOOR]", data.outdoor),
            hours: Unchecked::slice("data[D_HOURS]", data.hours),
            op_count: Unchecked::slice("data[D_OP_COUNT]", data.op_count),
            fixed_w: Unchecked::slice("data[D_FIXED_W]", data.fixed_w),
        }
    }
}

/// Returns the operating heat of a device as compiled code reads it.
fn op_heat_of<'a>(data: &ThermalArrays<'a>) -> Result<Unchecked<'a, f64, 2>, Error> {
    Ok(Unchecked::of("data[D_OP_HEAT]", data.op_heat)?)
}

/// Returns the electric table of a device as compiled code reads it.
fn op_electric_of<'a>(data: &ThermalArrays<'a>) -> Result<Unchecked<'a, f64, 2>, Error> {
    Ok(Unchecked::of("data[D_OP_ELECTRIC]", data.op_electric)?)
}

/// The matrices of the room model as compiled code reads them.
struct DynamicsViews<'a> {
    a: Unchecked<'a, f64, 3>,
    b: Unchecked<'a, f64, 2>,
    e: Unchecked<'a, f64, 2>,
}

impl<'a> DynamicsViews<'a> {
    /// Returns the views; an array of another number of dimensions is an error, as numba
    /// refuses the call of a function that reads the matrices.
    fn of(data: &ThermalArrays<'a>) -> Result<Self, Error> {
        Ok(Self {
            a: Unchecked::of("data[D_A]", data.a)?,
            b: Unchecked::of("data[D_B]", data.b)?,
            e: Unchecked::of("data[D_E]", data.e)?,
        })
    }
}

/// Returns the run time `min(heat / first point, 1)` of a slot, 0 where it cannot run
/// (0 ... 1).
///
/// Port of `thermal.py:heat_share`, compiled code.
///
/// # Errors
///
/// See [`Error`]: a slot outside the arrays, or an operating table without a column.
/// `TypingError` for an operating heat of another number of dimensions than two; the
/// other arrays of `data` are not read and can have any.
pub fn heat_share(data: &ThermalArrays<'_>, slot: usize, heat_w: f64) -> Result<f64, Error> {
    let op_heat = op_heat_of(data)?;
    compiled_ints(&[slot])?;
    let views = ThermalViews::of(data);
    if views.op_count.get(slot)? == 0 || heat_w <= RUN_TOLERANCE_W {
        return Ok(0.0);
    }
    // The divisor is at least the tolerance or NaN.
    Ok(py::min(
        heat_w / py::max(op_heat.get([slot, 0])?, RUN_TOLERANCE_W),
        1.0,
    ))
}

/// Returns the electric energy of a slot \[Wh\] and whether the heat is supported.
///
/// Port of `thermal.py:thermal_electric_wh`, compiled code.
///
/// - `data`: arrays of the device.
/// - `slot`: slot index.
/// - `heat_w`: delivered heat during the slot \[W\].
/// - `previous_share`: run time of the slot before (1 if the heat pump was running before
///   slot 0, else 0); the ramp `max(0, share - previous_share)` carries the start energy.
///
/// `supported` is false where the heat lies outside the operating table of the slot (the
/// energy is then that of zero heat).
///
/// # Errors
///
/// See [`Error`]: a slot outside the arrays. The electric power of the first operating
/// point is read in every call, also without heat: for an operating table without a
/// column that is outside the array ([`Error::Undefined`]). `TypingError` for an operating
/// heat or an electric table of another number of dimensions than two; the matrices of
/// the room model are not read and can have any.
pub fn thermal_electric_wh(
    data: &ThermalArrays<'_>,
    slot: usize,
    heat_w: f64,
    previous_share: f64,
) -> Result<(f64, bool), Error> {
    op_heat_of(data)?;
    let op_electric = op_electric_of(data)?;
    compiled_ints(&[slot])?;
    let views = ThermalViews::of(data);
    let mut base = base_electric_w(data.op_heat, data.op_electric, data.op_count, slot, heat_w)?;
    let supported = base >= 0.0;
    if !supported {
        base = 0.0;
    }
    let scalars = &data.scalars;
    let share = if supported {
        heat_share(data, slot, heat_w)?
    } else {
        0.0
    };
    let power = base + views.fixed_w.get(slot)? + scalars[S_AUXILIARY_W] * share;
    let mut energy = power * views.hours.get(slot)?;
    let ramp = py::max(share - previous_share, 0.0);
    // The compressor starts at its first operating point.
    let start_w = op_electric.get([slot, 0])?;
    energy += ramp * (scalars[S_STARTUP_WH] + scalars[S_WARMUP_S] / 3600.0 * start_w);
    Ok((energy, supported))
}

/// Returns whether the electricity of a running slot stays within the power limit.
///
/// Port of `thermal.py:electric_within_limit`, compiled code.
///
/// - `heat_w`: delivered heat during the slot \[W\]; a slot without heat is not checked
///   (standby alone cannot be avoided).
/// - `energy_wh`: electric energy of the slot \[Wh\] as [`thermal_electric_wh`] returns it,
///   the energy of a start included.
///
/// # Errors
///
/// See [`Error`]: a slot outside the hours. The function reads no array of several
/// dimensions, so those of `data` can have any number of them.
pub fn electric_within_limit(
    data: &ThermalArrays<'_>,
    slot: usize,
    heat_w: f64,
    energy_wh: f64,
) -> Result<bool, Error> {
    compiled_ints(&[slot])?;
    let views = ThermalViews::of(data);
    if heat_w <= RUN_TOLERANCE_W {
        return Ok(true);
    }
    let hours = views.hours.get(slot)?;
    Ok(energy_wh <= (data.scalars[S_LIMIT_W] + ELECTRIC_LIMIT_TOLERANCE_W) * hours)
}

/// Advances one slot: writes the next temperatures, returns its electricity.
///
/// Port of `thermal.py:thermal_step`, compiled code.
///
/// - `temperature`: temperatures at the start of the slot.
/// - `heat_w`: delivered heat during the slot \[W\].
/// - `previous_share`: run share of the slot before.
/// - `out_temperature`: result, temperatures at the end of the slot.
///
/// Returns `(electric_wh, supported)` as [`thermal_electric_wh`].
///
/// # Errors
///
/// See [`Error`]: a slot or a state outside the arrays (the matrices are read for as many
/// states as `temperature` has), an `out_temperature` that is shorter than `temperature`.
/// The temperatures before the failing one are written.
pub fn thermal_step(
    data: &ThermalArrays<'_>,
    slot: usize,
    temperature: &[f64],
    heat_w: f64,
    previous_share: f64,
    out_temperature: &mut [f64],
) -> Result<(f64, bool), Error> {
    let dynamics = DynamicsViews::of(data)?;
    op_heat_of(data)?;
    op_electric_of(data)?;
    compiled_ints(&[slot])?;
    let views = ThermalViews::of(data);
    let mut out_temperature = UncheckedMut::slice("out_temperature", out_temperature);
    let outdoor = views.outdoor.get(slot)?;
    let states = temperature.len();
    for i in 0..states {
        let mut value = dynamics.b.get([slot, i])? * heat_w + dynamics.e.get([slot, i])? * outdoor;
        for (j, &state) in temperature.iter().enumerate() {
            value += dynamics.a.get([slot, i, j])? * state;
        }
        out_temperature.set(i, value)?;
    }
    thermal_electric_wh(data, slot, heat_w, previous_share)
}

/// Simulates the slots `start_slot ... slots - 1` of a heat plan.
///
/// Port of `thermal.py:run_thermal`, compiled code.
///
/// - `start_slot`: first simulated slot.
/// - `temperature0`: temperatures at the start of `start_slot`.
/// - `previous_share`: run share of the slot before `start_slot`.
/// - `heat_w`: heat power per slot of the whole horizon \[W\]; its length is the number of
///   slots.
/// - `temperatures`: result `(slots - start_slot + 1, n)`, temperatures at the start of
///   each simulated slot and after the last one.
/// - `electric_wh`: result `(slots - start_slot,)`, electric energy per slot \[Wh\].
/// - `share`: result `(slots - start_slot,)`, run share of each simulated slot.
///
/// Returns 0, or the 1-based slot whose heat is outside the operating table.
///
/// # Errors
///
/// See [`Error`]: a heat plan longer than the arrays of the device, or a result array
/// that is too small, makes the compiled code read or write outside an array. What was
/// written before stays written.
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
) -> Result<usize, Error> {
    DynamicsViews::of(data)?;
    op_heat_of(data)?;
    op_electric_of(data)?;
    let mut temperatures: UncheckedMut<'_, f64, 2> =
        UncheckedMut::of("temperatures", temperatures)?;
    compiled_ints(&[start_slot])?;
    let mut electric_wh = UncheckedMut::slice("electric_wh", electric_wh);
    let mut share = UncheckedMut::slice("share", share);
    let states = temperature0.len();
    for (i, &value) in temperature0.iter().enumerate() {
        temperatures.set([0, i], value)?;
    }
    let mut status = STATUS_OK;
    let mut previous = previous_share;
    let mut current = vec![0.0; states];
    let mut following = vec![0.0; states];
    for (slot, &heat) in heat_w.iter().enumerate().skip(start_slot) {
        let index = slot - start_slot;
        for (i, value) in current.iter_mut().enumerate() {
            *value = temperatures.get([index, i])?;
        }
        let (energy, supported) =
            thermal_step(data, slot, &current, heat, previous, &mut following)?;
        if !supported && status == STATUS_OK {
            status = slot + 1;
        }
        for (i, &value) in following.iter().enumerate() {
            temperatures.set([index + 1, i], value)?;
        }
        electric_wh.set(index, energy)?;
        previous = heat_share(data, slot, heat)?;
        share.set(index, previous)?;
    }
    Ok(status)
}

/// Measures the violation of the room temperature bands in Kelvin hours.
///
/// Port of `thermal.py:comfort_hours`, compiled code.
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
///
/// # Errors
///
/// See [`Error`]: more rows of temperatures than the hours cover, bounds of different
/// lengths (the number of slots is that of `comfort_min`; without any, the band is slot -1),
/// temperatures without a column, an `out` of less than 3 values. `out` is written at the
/// end, so before an error only the values before the failing one.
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
) -> Result<(), Error> {
    let temperatures: Unchecked<'_, f64, 2> = Unchecked::of("temperatures", temperatures)?;
    let under_weight: Unchecked<'_, f64, 2> = Unchecked::of("under_weight", under_weight)?;
    compiled_ints(&[start_slot])?;
    let comfort_min = Unchecked::slice("comfort_min", comfort_min);
    let comfort_max = Unchecked::slice("comfort_max", comfort_max);
    let protection_min = Unchecked::slice("protection_min", protection_min);
    let hours = Unchecked::slice("hours", hours);
    let mut out = UncheckedMut::slice("out", out);
    let slots = signed(comfort_min.shape()[0]);
    let start_slot = signed(start_slot);
    let mut under = 0.0;
    let mut over = 0.0;
    let mut protection = 0.0;
    for index in 1..signed(temperatures.shape()[0]) {
        // 64 bit ints that wrap, as in compiled code.
        let slot = start_slot.wrapping_add(index);
        let band = if slot < slots { slot } else { slots - 1 };
        let room = temperatures.get((index, 0_i64))?;
        let weight = hours.get(slot.wrapping_sub(1))?;
        if room < comfort_min.get(band)? {
            // The difference is positive (or infinite) here, so min() never sees a NaN
            // first: the order of its arguments does not show.
            let first = py::min(comfort_min.get(band)? - room, UNDER_TIER_WIDTHS_K[0]);
            let second = py::min(
                comfort_min.get(band)? - room - first,
                UNDER_TIER_WIDTHS_K[1],
            );
            let third = comfort_min.get(band)? - room - first - second;
            under += (under_weight.get((band, 0_i64))? * first
                + under_weight.get((band, 1_i64))? * second
                + under_weight.get((band, 2_i64))? * third)
                * weight;
        }
        if room > comfort_max.get(band)? {
            over += (room - comfort_max.get(band)?) * weight;
        }
        if room < protection_min.get(band)? {
            protection += (protection_min.get(band)? - room) * weight;
        }
    }
    out.set(0_usize, under)?;
    out.set(1_usize, over)?;
    out.set(2_usize, protection)?;
    Ok(())
}

/// Returns the largest heat up to `heat_w` whose slot stays within the electric power
/// limit.
///
/// Port of `thermal.py:fit_electric_limit`.
///
/// The largest heat that fits is found by bisection between 0 (always fits) and `heat_w`.
/// That finds the largest such heat if the electricity of the slot (the energy of the
/// start included) does not fall with the heat; the reference assumes that and does not
/// check it (operating points whose electric power falls pass the validation), and the
/// bisection then ends at one of the heats that fit. The energy budget
/// `electric_budget_wh` accounts for power available to the source from the grid; the
/// Python default is `inf`.
///
/// # Errors
///
/// See [`Error`]: a slot outside the horizon is read without a check by the compiled
/// functions this one calls.
pub fn fit_electric_limit(
    unit: &ThermalParams,
    slot: usize,
    heat_w: f64,
    previous_share: f64,
    electric_budget_wh: f64,
) -> Result<f64, Error> {
    let data = unit.arrays();
    let fits = |heat: f64| -> Result<bool, Error> {
        let (energy, _) = thermal_electric_wh(&data, slot, heat, previous_share)?;
        Ok(heat <= RUN_TOLERANCE_W
            || (energy <= electric_budget_wh && electric_within_limit(&data, slot, heat, energy)?))
    };
    if fits(heat_w)? {
        return Ok(heat_w);
    }
    let mut low = 0.0;
    let mut high = heat_w;
    for _ in 0..60 {
        let middle = 0.5 * (low + high);
        if fits(middle)? {
            low = middle;
        } else {
            high = middle;
        }
    }
    Ok(low)
}

/// Returns a heat plan cut back to what the device can do.
///
/// Port of `thermal.py:clip_heat_plan`.
///
/// The heat of every slot lies in 0 ... highest heat of the slot (0 where the heat pump
/// must not run), and the electricity of a running slot, the energy of its start included,
/// stays within the electric power limit; slots are cut in time order since the start
/// energy depends on the run share before. Heat that is already allowed stays as it is.
///
/// The cut to the highest heat is numpy's `clip`, with its broadcasting: a plan of one
/// value counts for every slot, and for a device of one slot every value of the plan is
/// cut to the limit of that slot (and only the first one to the electric limit).
///
/// # Errors
///
/// `ValueError` of numpy for a plan of another length ("operands could not be broadcast
/// together with shapes (3,) () (2,) ", with the blank at the end). `IndexError` of numpy
/// for a plan without values and a device of one slot ("index 0 is out of bounds for axis
/// 0 with size 0").
pub fn clip_heat_plan(unit: &ThermalParams, heat_w: &[f64]) -> Result<Vec<f64>, Error> {
    let slots = unit.slots();
    let limit = unit.heat_limit_w();
    // np.clip(heat_w, 0.0, limit)
    let length = broadcast_length(&[Some(heat_w.len()), None, Some(slots)])?;
    let mut result: Vec<f64> = (0..length)
        .map(|position| {
            let heat = heat_w[if heat_w.len() == 1 { 0 } else { position }];
            let top = limit[if slots == 1 { 0 } else { position }];
            np::clip(heat, 0.0, top)
        })
        .collect();
    for heat in &mut result {
        // `<=`: with `<` a heat of exactly the tolerance would stay here and be set to 0 by
        // the same test after the fit below (the fit does not raise a heat), so no result
        // tells the two apart.
        if *heat <= RUN_TOLERANCE_W {
            *heat = 0.0;
        }
    }
    let data = unit.arrays();
    let mut previous = if unit.initial_running { 1.0 } else { 0.0 };
    for slot in 0..slots {
        // The result is shorter than the horizon only for no value and one slot.
        let Some(&planned) = result.get(slot) else {
            return Err(Error::Index(format!(
                "index {slot} is out of bounds for axis 0 with size {}",
                result.len()
            )));
        };
        let mut heat = planned;
        // `>`: with `>=` a heat of 0 would be fitted too. No heat always fits the limit,
        // the fit returns it as it is, and the test below sets it to 0 again: the same
        // result, as long as the first column of the electric table can be read.
        if heat > 0.0 {
            heat = fit_electric_limit(unit, slot, heat, previous, f64::INFINITY)?;
            if heat <= RUN_TOLERANCE_W {
                heat = 0.0;
            }
        }
        result[slot] = heat;
        previous = heat_share(&data, slot, heat)?;
    }
    Ok(result)
}
