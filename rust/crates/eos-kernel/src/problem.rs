//! Algorithm neutral description of a planning task and of a plan for it.
//!
//! Port of `akkudoktoreos/optimization/kernel/problem.py`.
//!
//! [`PlanningProblem`] holds everything that is given: the time grid, the forecasts, the
//! devices with their initial state and the grid connection. [`Plan`] holds what an
//! algorithm decides: one value per device and slot for each control. Neither knows how a
//! plan is found.

use std::ops::Deref;
use std::sync::OnceLock;

use eos_models::Error;
use eos_models::appliance::{ApplianceParams, pack_appliances};
use eos_models::inverter::{InverterParams, pack_inverters};
use eos_models::storage::{
    StorageParams, levels_with_steps, pack_discharge_floors, pack_storages, rates_without_order,
};
use eos_models::thermal::ThermalParams;
use eos_numeric::NdArray;
use eos_numeric::pyfmt::{float_repr, shape_repr};

use crate::selfconsumption::load_table;

/// Limits of the grid connection; `None` means unlimited.
///
/// The feed-in limit is physical (the inverter curtails, a loss); the import limit is only
/// reported as excess energy.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GridConnection {
    /// Maximum power drawn from the grid \[W\].
    pub import_limit_w: Option<f64>,
    /// Maximum power fed into the grid \[W\].
    pub export_limit_w: Option<f64>,
}

/// The arguments of the Python constructor `PlanningProblem(...)`: the given data of a
/// planning task as they are given.
///
/// [`PlanningProblem::new`] validates them. All series have one value per slot. Energies
/// are per slot \[Wh\], prices per Wh. The forecasts of slot 0 are already reduced to the
/// part of the slot still ahead when `first_slot_fraction` is below 1; the fraction itself
/// scales the power limits of slot 0.
#[derive(Debug, Clone)]
pub struct PlanningProblemArgs {
    /// Duration of a slot \[h\].
    pub slot_duration_h: f64,
    /// PV generation per slot \[Wh\].
    pub pv_wh: Vec<f64>,
    /// Base load per slot \[Wh\] (without appliances, vehicles and grid charging).
    pub load_wh: Vec<f64>,
    /// Price of grid import per slot \[EUR/Wh\].
    pub import_price_per_wh: Vec<f64>,
    /// Remuneration of grid export per slot \[EUR/Wh\].
    pub feed_in_tariff_per_wh: Vec<f64>,
    /// House batteries. Plan arrays follow this order.
    pub batteries: Vec<StorageParams>,
    /// Electric vehicles. Plan arrays follow this order.
    pub vehicles: Vec<StorageParams>,
    /// Inverters; each refers to its battery by index (or has none).
    pub inverters: Vec<InverterParams>,
    /// Household appliances.
    pub appliances: Vec<ApplianceParams>,
    /// Cycles per appliance (width of the plan's start array); empty for 1 each.
    pub appliance_cycles: Vec<usize>,
    /// Thermal devices (heat pumps with a room model). Plan arrays follow this order. Their
    /// electricity is added to the base load; every device covers the whole horizon.
    pub thermal: Vec<ThermalParams>,
    /// Grid connection limits.
    pub grid: GridConnection,
    /// Part of slot 0 still ahead, in (0, 1].
    pub first_slot_fraction: f64,
    /// Feed-in under direct marketing: negative tariff exports nothing, batteries may
    /// export to the grid at a positive tariff.
    pub direct_marketing: bool,
    /// PV generation after the horizon, per slot \[Wh\] (lookahead of the terminal value);
    /// empty without lookahead. The four tail series have equal length.
    pub tail_pv_wh: Vec<f64>,
    /// Base load after the horizon \[Wh\].
    pub tail_load_wh: Vec<f64>,
    /// Import price after the horizon \[EUR/Wh\].
    pub tail_import_price_per_wh: Vec<f64>,
    /// Feed-in tariff after the horizon \[EUR/Wh\].
    pub tail_feed_in_tariff_per_wh: Vec<f64>,
    /// Part of `load_wh` that stands for battery reserves planned as a margin on the load
    /// forecast \[Wh\]; empty without one. The plan provides for it as for the rest of the
    /// load. The terminal value leaves it out, as the tail does.
    pub load_margin_wh: Vec<f64>,
}

impl PlanningProblemArgs {
    /// Returns the arguments with the defaults of the Python dataclass for all that are
    /// optional there: no devices, no grid limits, a whole first slot, no direct marketing,
    /// no tail.
    ///
    /// The constructor of `problem.py:PlanningProblem`, before its validation.
    #[must_use]
    pub fn new(
        slot_duration_h: f64,
        pv_wh: Vec<f64>,
        load_wh: Vec<f64>,
        import_price_per_wh: Vec<f64>,
        feed_in_tariff_per_wh: Vec<f64>,
    ) -> Self {
        Self {
            slot_duration_h,
            pv_wh,
            load_wh,
            import_price_per_wh,
            feed_in_tariff_per_wh,
            batteries: Vec::new(),
            vehicles: Vec::new(),
            inverters: Vec::new(),
            appliances: Vec::new(),
            appliance_cycles: Vec::new(),
            thermal: Vec::new(),
            grid: GridConnection::default(),
            first_slot_fraction: 1.0,
            direct_marketing: false,
            tail_pv_wh: Vec::new(),
            tail_load_wh: Vec::new(),
            tail_import_price_per_wh: Vec::new(),
            tail_feed_in_tariff_per_wh: Vec::new(),
            load_margin_wh: Vec::new(),
        }
    }
}

/// The flat arrays of the kernel: the dict of `PlanningProblem.kernel_arrays()` with one
/// field per key.
#[derive(Debug, Clone, PartialEq)]
pub struct KernelArrays {
    /// Slot duration, first slot fraction, direct marketing flag, grid limits (NaN for
    /// none), see the constants `C_*` of [`crate::core`].
    pub constants: Vec<f64>,
    /// Storage scalars (batteries first, then vehicles).
    pub storage_fields: NdArray<f64>,
    /// Storage curves.
    pub storage_tables: NdArray<f64>,
    /// Charge levels per storage.
    pub storage_rates: NdArray<f64>,
    /// Per storage and slot 1.0 where charging is possible.
    pub storage_available: NdArray<f64>,
    /// Per storage and slot the discharge floor \[Wh\].
    pub storage_floor: NdArray<f64>,
    /// Inverter scalars.
    pub inverter_fields: NdArray<f64>,
    /// Inverter curve fractions.
    pub curve_x: NdArray<f64>,
    /// Inverter curve efficiencies.
    pub curve_y: NdArray<f64>,
    /// Appliance cycle energy per slot.
    pub run_energy: NdArray<f64>,
    /// Appliance cycle length.
    pub run_slots: NdArray<i64>,
    /// Appliance fixed load.
    pub pinned: NdArray<f64>,
    /// Mean load axis of the direct consumption table.
    pub load_axis: &'static [f64],
    /// Minute load levels of the table.
    pub load_levels: &'static [f64],
    /// Probabilities of the table.
    pub load_values: &'static NdArray<f64>,
    /// State of charge of all storages at slot 0 \[Wh\]; not cut at the maximum state.
    pub initial_soc_wh: Vec<f64>,
}

/// The given data of a planning task, validated.
///
/// This is the Python dataclass `problem.py:PlanningProblem` after its `__post_init__`:
/// `appliance_cycles` holds one entry per appliance. It is created by
/// [`PlanningProblem::new`] only, and the fields of [`PlanningProblemArgs`] are read
/// through it (`problem.pv_wh`).
///
/// A problem cannot be changed after it was built. That is stricter than the reference:
/// its frozen dataclass refuses to replace a field, but the arrays in the fields can still
/// be written (`problem.pv_wh[0] = 1.0`), and the arrays of the kernel are built from them
/// at the first use. Nothing in `src/akkudoktoreos` writes to them. See "What the port
/// does differently" in `rust/PORTING.md`.
#[derive(Debug, Clone)]
pub struct PlanningProblem {
    args: PlanningProblemArgs,
    kernel_cache: OnceLock<Result<KernelArrays, Error>>,
}

impl Deref for PlanningProblem {
    type Target = PlanningProblemArgs;

    fn deref(&self) -> &PlanningProblemArgs {
        &self.args
    }
}

impl PlanningProblem {
    /// Validates the data.
    ///
    /// Port of `problem.py:PlanningProblem.__post_init__`.
    ///
    /// # Errors
    ///
    /// `ValueError` with the message of the reference: series of different lengths, a slot
    /// duration that is not positive, a load margin of another length or with a negative
    /// value, a first slot fraction outside of (0, 1], no inverter,
    /// a battery without exactly one inverter, a vehicle that is not marked as one, cycles
    /// for another number of appliances, a thermal device with another horizon.
    pub fn new(args: PlanningProblemArgs) -> Result<Self, Error> {
        let mut args = args;
        let slots = args.pv_wh.len();
        for (name, series) in [
            ("load_wh", &args.load_wh),
            ("import_price_per_wh", &args.import_price_per_wh),
            ("feed_in_tariff_per_wh", &args.feed_in_tariff_per_wh),
        ] {
            if series.len() != slots {
                return Err(Error::Value(format!(
                    "{name} must have {slots} values like pv_wh."
                )));
            }
        }
        let tail = args.tail_pv_wh.len();
        if [
            &args.tail_load_wh,
            &args.tail_import_price_per_wh,
            &args.tail_feed_in_tariff_per_wh,
        ]
        .iter()
        .any(|series| series.len() != tail)
        {
            return Err(Error::Value(
                "The four tail series must have equal length.".to_owned(),
            ));
        }
        if !args.load_margin_wh.is_empty() && args.load_margin_wh.len() != slots {
            return Err(Error::Value(format!(
                "load_margin_wh must be empty or have {slots} values like pv_wh."
            )));
        }
        // `np.any(margin < 0.0)`: a NaN is not negative.
        if args.load_margin_wh.iter().any(|&value| value < 0.0) {
            return Err(Error::Value(
                "load_margin_wh must not be negative.".to_owned(),
            ));
        }
        // Python: `not slot_duration_h > 0.0`, which is also true for a NaN.
        let duration_is_positive = args.slot_duration_h > 0.0;
        if !duration_is_positive {
            return Err(Error::Value("slot_duration_h must be positive.".to_owned()));
        }
        let fraction_is_valid = 0.0 < args.first_slot_fraction && args.first_slot_fraction <= 1.0;
        if !fraction_is_valid {
            return Err(Error::Value(format!(
                "first_slot_fraction must be in (0, 1], got {}.",
                float_repr(args.first_slot_fraction)
            )));
        }
        if args.inverters.is_empty() {
            return Err(Error::Value(
                "At least one inverter is required.".to_owned(),
            ));
        }
        let mut attached: Vec<usize> = args
            .inverters
            .iter()
            .filter_map(|inverter| inverter.battery_index)
            .collect();
        attached.sort_unstable();
        if !attached.iter().copied().eq(0..args.batteries.len()) {
            return Err(Error::Value(
                "Each battery needs exactly one inverter that refers to its index.".to_owned(),
            ));
        }
        if args.vehicles.iter().any(|vehicle| !vehicle.is_vehicle) {
            return Err(Error::Value(
                "Vehicles must be storages with is_vehicle=True.".to_owned(),
            ));
        }
        if args.appliance_cycles.is_empty() {
            args.appliance_cycles = vec![1; args.appliances.len()];
        }
        if args.appliance_cycles.len() != args.appliances.len() {
            return Err(Error::Value(
                "appliance_cycles needs one entry per appliance.".to_owned(),
            ));
        }
        for unit in &args.thermal {
            if unit.slots() != slots {
                return Err(Error::Value(format!(
                    "A thermal device covers {} slots, the problem has {slots}.",
                    unit.slots()
                )));
            }
        }
        Ok(Self {
            args,
            kernel_cache: OnceLock::new(),
        })
    }

    /// Returns the number of slots of the horizon.
    ///
    /// Port of `problem.py:PlanningProblem.slots`.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.pv_wh.len()
    }

    /// Returns the flat arrays of the kernel (built once).
    ///
    /// Port of `problem.py:PlanningProblem.kernel_arrays`.
    ///
    /// # Errors
    ///
    /// What packing the storages raises in the reference: `ValueError` for a limit table
    /// of another length than 1 or 101 or an efficiency curve without points, and with a
    /// grid import limit what [`levels_with_steps`] returns for the charge power step of a
    /// battery (its `Undefined` included).
    ///
    /// A battery with several charge rates of which one is NaN has levels in an order that
    /// does not follow from its values ([`rates_without_order`]), and the reference goes
    /// on with them. So what it raises after that comes first: the exception of a battery
    /// behind it, and of packing the storages. Only if nothing raises is the result
    /// [`Error::Undefined`].
    ///
    /// A failure is kept like a result: every later call returns the same error. The
    /// reference keeps only a result and builds the arrays again after a failure. For the
    /// same problem that fails again in the same way; it differs only if an array inside
    /// the problem was written in between, which a problem of this port does not allow.
    pub fn kernel_arrays(&self) -> Result<&KernelArrays, Error> {
        self.kernel_cache
            .get_or_init(|| self.build_kernel_arrays())
            .as_ref()
            .map_err(Clone::clone)
    }

    /// Builds the flat arrays of the kernel.
    fn build_kernel_arrays(&self) -> Result<KernelArrays, Error> {
        let mut storages = self.batteries.clone();
        let mut without_order = None;
        if self.grid.import_limit_w.is_some() {
            // A battery that cannot take a level falls back to the next lower one it can
            // set.
            for battery in &mut storages {
                match levels_with_steps(battery) {
                    Ok(levels) => battery.charge_rates = levels,
                    // The reference has levels in some order here and goes on. The rates
                    // stay as they are: packing them finds the same.
                    Err(Error::Undefined(reason)) if rates_without_order(&battery.charge_rates) => {
                        without_order.get_or_insert(Error::Undefined(reason));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        storages.extend(self.vehicles.iter().cloned());
        let packed = pack_storages(&storages, self.slot_duration_h, self.slots())?;
        if let Some(no_order) = without_order {
            return Err(no_order);
        }
        let inverters = pack_inverters(&self.inverters)?;
        let appliances = pack_appliances(&self.appliances, self.slots())?;
        let table = load_table();
        let constants = vec![
            self.slot_duration_h,
            self.first_slot_fraction,
            if self.direct_marketing { 1.0 } else { 0.0 },
            self.grid.import_limit_w.unwrap_or(f64::NAN),
            self.grid.export_limit_w.unwrap_or(f64::NAN),
        ];
        let fields = &packed.fields;
        // Not cut at the ceiling: a battery above it, e.g. after a periodic full charge,
        // holds the energy. The ceiling only bars further charging.
        let initial_soc_wh = (0..storages.len())
            .map(|storage| fields[[storage, 5]] / 100.0 * fields[[storage, 0]])
            .collect();
        Ok(KernelArrays {
            constants,
            storage_floor: pack_discharge_floors(&storages, self.slots())?,
            storage_fields: packed.fields,
            storage_tables: packed.tables,
            storage_rates: packed.rates,
            storage_available: packed.available,
            inverter_fields: inverters.fields,
            curve_x: inverters.curve_x,
            curve_y: inverters.curve_y,
            run_energy: appliances.run_energy,
            run_slots: appliances.run_slots,
            pinned: appliances.pinned,
            load_axis: &table.axis,
            load_levels: &table.levels,
            load_values: &table.values,
            initial_soc_wh,
        })
    }
}

/// The control values of one battery in one slot, as stored in a [`Plan`].
///
/// Port of `problem.py:BatteryControls`. The order is the column order of the battery
/// action tables (grid charge, discharge ceiling, PV charge, export), see
/// [`BatteryControls::to_array`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryControls {
    /// Grid charge level.
    pub grid_charge: f64,
    /// Discharge ceiling.
    pub discharge_limit: f64,
    /// PV charge ceiling.
    pub pv_charge: f64,
    /// Grid export level.
    pub export: f64,
}

impl BatteryControls {
    /// Returns the values in the column order of the battery action tables, as
    /// `np.asarray` of the named tuple.
    #[must_use]
    pub fn to_array(self) -> [f64; 4] {
        [
            self.grid_charge,
            self.discharge_limit,
            self.pv_charge,
            self.export,
        ]
    }
}

/// The decisions of a plan: one value per device and slot.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Grid charge level per battery, factor of its rated charge power (0 = no grid
    /// charging), shape `(batteries, slots)`. A level the inverter cannot execute is
    /// reduced to its `max_ac_charge_power_w`.
    pub battery_grid_charge: NdArray<f64>,
    /// Discharge ceiling per battery as factor of its rated discharge power, shape
    /// `(batteries, slots)`. The battery covers at most this share of the maximum power of
    /// the remaining load, never more than the load; 0 forbids discharging into the house.
    pub battery_discharge_limit: NdArray<f64>,
    /// PV charge ceiling per battery as factor of its rated charge power, shape
    /// `(batteries, slots)`. 1 lets the battery take the whole PV surplus, 0 forbids PV
    /// charging. Between them the battery takes at most this power and the rest of the
    /// surplus is fed in.
    pub battery_pv_charge: NdArray<f64>,
    /// Grid export level per battery, factor of its rated discharge power (direct
    /// marketing only; 0 = no export), shape `(batteries, slots)`.
    pub battery_export: NdArray<f64>,
    /// Charge level per vehicle, factor of its rated charge power, shape
    /// `(vehicles, slots)`.
    pub vehicle_charge: NdArray<f64>,
    /// Start slot of each appliance cycle (-1 = not run), shape `(appliances, cycles)`.
    pub appliance_starts: NdArray<i64>,
    /// Heat power per thermal device and slot \[W\], shape `(devices, slots)`; 0 or a
    /// value of the operating table of the slot. Empty, shape `(0, 0)`, without thermal
    /// devices.
    pub thermal_heat_w: NdArray<f64>,
}

impl Plan {
    /// Returns a plan without thermal devices: `thermal_heat_w` has its Python default, an
    /// empty array of shape `(0, 0)`.
    ///
    /// The constructor of `problem.py:Plan` with its required arguments.
    #[must_use]
    pub fn new(
        battery_grid_charge: NdArray<f64>,
        battery_discharge_limit: NdArray<f64>,
        battery_pv_charge: NdArray<f64>,
        battery_export: NdArray<f64>,
        vehicle_charge: NdArray<f64>,
        appliance_starts: NdArray<i64>,
    ) -> Self {
        Self {
            battery_grid_charge,
            battery_discharge_limit,
            battery_pv_charge,
            battery_export,
            vehicle_charge,
            appliance_starts,
            thermal_heat_w: NdArray::filled(&[0, 0], 0.0),
        }
    }

    /// Returns a plan with copies of all arrays.
    ///
    /// Port of `problem.py:Plan.copy`.
    #[must_use]
    pub fn copy(&self) -> Self {
        self.clone()
    }

    /// Returns the plan that lets batteries discharge and charge from PV, nothing else.
    ///
    /// Port of `problem.py:Plan.idle`.
    ///
    /// # Errors
    ///
    /// `ValueError` of numpy for a number of appliance cycles it has no array for: the
    /// starts have one column per cycle of the appliance with the most ("Maximum allowed
    /// dimension exceeded" above `i64::MAX`, "array is too big; ..." for more bytes than
    /// that). [`Error::Undefined`] for an array of more than 2^35 bytes, see
    /// [`Error::Undefined`].
    pub fn idle(problem: &PlanningProblem) -> Result<Self, Error> {
        let batteries = problem.batteries.len();
        let slots = problem.slots();
        let cycles = problem.appliance_cycles.iter().copied().max().unwrap_or(1);
        Ok(Self {
            battery_grid_charge: NdArray::try_filled(&[batteries, slots], 0.0)?,
            battery_discharge_limit: NdArray::try_filled(&[batteries, slots], 1.0)?,
            battery_pv_charge: NdArray::try_filled(&[batteries, slots], 1.0)?,
            battery_export: NdArray::try_filled(&[batteries, slots], 0.0)?,
            vehicle_charge: NdArray::try_filled(&[problem.vehicles.len(), slots], 0.0)?,
            appliance_starts: NdArray::try_filled(&[problem.appliances.len(), cycles], -1)?,
            thermal_heat_w: NdArray::try_filled(&[problem.thermal.len(), slots], 0.0)?,
        })
    }

    /// Checks that the plan matches the problem.
    ///
    /// Port of `problem.py:Plan.validate`.
    ///
    /// # Errors
    ///
    /// `ValueError` with the message of the reference for an array of another shape than
    /// the problem gives.
    pub fn validate(&self, problem: &PlanningProblem) -> Result<(), Error> {
        let batteries = problem.batteries.len();
        let slots = problem.slots();
        for (name, array, rows) in [
            ("battery_grid_charge", &self.battery_grid_charge, batteries),
            (
                "battery_discharge_limit",
                &self.battery_discharge_limit,
                batteries,
            ),
            ("battery_pv_charge", &self.battery_pv_charge, batteries),
            ("battery_export", &self.battery_export, batteries),
            (
                "vehicle_charge",
                &self.vehicle_charge,
                problem.vehicles.len(),
            ),
        ] {
            if array.shape() != [rows, slots] {
                return Err(Error::Value(format!(
                    "{name} has shape {}, expected {}.",
                    shape_repr(array.shape()),
                    shape_repr(&[rows, slots])
                )));
            }
        }
        let starts = self.appliance_starts.shape();
        if starts.len() != 2 || starts[0] != problem.appliances.len() {
            return Err(Error::Value(
                "appliance_starts needs one row per appliance.".to_owned(),
            ));
        }
        let heat = self.thermal_heat_w.shape();
        if !problem.thermal.is_empty() {
            let expected = [problem.thermal.len(), slots];
            if heat != expected {
                return Err(Error::Value(format!(
                    "thermal_heat_w has shape {}, expected {}.",
                    shape_repr(heat),
                    shape_repr(&expected)
                )));
            }
        } else if !self.thermal_heat_w.is_empty() {
            return Err(Error::Value(
                "thermal_heat_w must be empty without thermal devices.".to_owned(),
            ));
        }
        Ok(())
    }
}
