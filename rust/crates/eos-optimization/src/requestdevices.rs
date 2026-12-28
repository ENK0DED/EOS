//! The electrical devices of a planning request: the `ElectricDevices` of
//! `optimization/request/devices.py`.
//!

use eos_models::appliance::ApplianceParams;
use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_objective::objective::{FullChargeTarget, VehicleTarget};
use eos_objective::reserve::ReserveTargets;

use crate::task::{ApplianceInput, PlanningWarning};

/// The fields of `devices/settings/batterysettings.py:BatteriesCommonSettings` the search
/// settings are built from (`PlanningRequest._search`), as the validated model holds them.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySearchSettings {
    /// `discharge_rates`: discharge ceilings, ascending and in (0, 1]; `None` or empty for
    /// on/off discharging.
    pub discharge_rates: Option<Vec<f64>>,
    /// `adapter_supports_discharge_limit`.
    pub adapter_supports_discharge_limit: bool,
    /// `grid_export_rates`: export levels, ascending and in (0, 1]; `None` for full power.
    pub grid_export_rates: Option<Vec<f64>>,
    /// `pv_charge_switchable`.
    pub pv_charge_switchable: bool,
    /// `adapter_supports_pv_charge_limit`.
    pub adapter_supports_pv_charge_limit: bool,
}

/// `request/devices.py:ElectricDevices`: the electrical devices of the planning problem,
/// in plan order.
///
/// `vehicle_settings` of the reference is left out: only the resolver reads it.
pub struct ElectricDevices<'a> {
    /// `batteries`: house batteries.
    pub batteries: Vec<StorageParams>,
    /// `battery_ids`: their device ids.
    pub battery_ids: Vec<String>,
    /// `vehicles`: electric vehicles.
    pub vehicles: Vec<StorageParams>,
    /// `vehicle_ids`.
    pub vehicle_ids: Vec<String>,
    /// `inverters`: inverters, each attached to its battery by index.
    pub inverters: Vec<InverterParams>,
    /// `inverter_ids`.
    pub inverter_ids: Vec<String>,
    /// `appliances`: parameters of the household appliances.
    pub appliances: Vec<ApplianceParams>,
    /// `appliance_inputs`: their runs and allowed start slots.
    pub appliance_inputs: Vec<ApplianceInput<'a>>,
    /// `appliance_ids`.
    pub appliance_ids: Vec<String>,
    /// `vehicle_targets`: charge target per vehicle (`None` where none is active).
    pub vehicle_targets: Vec<Option<VehicleTarget>>,
    /// `full_charge_targets`: periodic full charge per battery (`None` where not due).
    pub full_charge_targets: Vec<Option<FullChargeTarget>>,
    /// `reserve_targets`: reserve for unplanned consumption per battery (`None` where it
    /// has none or no reserve window lies in the control horizon, and with `reserve_mode =
    /// "load_margin"`).
    pub reserve_targets: Vec<Option<ReserveTargets>>,
    /// `load_margin_wh`: load per control slot that stands for the reserves of the
    /// batteries with `reserve_mode = "load_margin"` \[Wh\]; empty without such a battery.
    /// Slot 0 holds the part still ahead.
    pub load_margin_wh: Vec<f64>,
    /// `battery_settings`: the settings behind the batteries (for the search levels).
    pub battery_settings: Vec<BatterySearchSettings>,
    /// `charge_rates`: positive grid charge levels of the batteries together, ascending,
    /// see [`pooled_charge_rates`].
    pub charge_rates: Vec<f64>,
    /// `warnings`: notes on inputs that were replaced or adjusted while resolving.
    pub warnings: Vec<PlanningWarning>,
}

impl Default for ElectricDevices<'_> {
    /// The defaults of the dataclass: no devices, charge rates `(1.0,)`.
    fn default() -> Self {
        Self {
            batteries: Vec::new(),
            battery_ids: Vec::new(),
            vehicles: Vec::new(),
            vehicle_ids: Vec::new(),
            inverters: Vec::new(),
            inverter_ids: Vec::new(),
            appliances: Vec::new(),
            appliance_inputs: Vec::new(),
            appliance_ids: Vec::new(),
            vehicle_targets: Vec::new(),
            full_charge_targets: Vec::new(),
            reserve_targets: Vec::new(),
            load_margin_wh: Vec::new(),
            battery_settings: Vec::new(),
            charge_rates: vec![1.0],
            warnings: Vec::new(),
        }
    }
}

/// `pooled_charge_rates`: the positive grid charge levels of all batteries together,
/// ascending.
///
/// Batteries with the same levels give these. Otherwise each battery takes its highest
/// level up to the common one, so the batteries together never charge at a power that one
/// of them may not have. Empty if no battery may charge from the grid.
#[must_use]
pub fn pooled_charge_rates(batteries: &[StorageParams]) -> Vec<f64> {
    let ascending = |mut rates: Vec<f64>| {
        rates.sort_by(f64::total_cmp);
        rates.dedup();
        rates
    };
    let own: Vec<Vec<f64>> = batteries
        .iter()
        .map(|unit| {
            ascending(
                unit.charge_rates
                    .iter()
                    .copied()
                    .filter(|&rate| rate > 0.0)
                    .collect(),
            )
        })
        .collect();
    let common = ascending(own.iter().flatten().copied().collect());
    let powers: Vec<f64> = batteries
        .iter()
        .map(|unit| unit.max_charge_power_w)
        .collect();
    let power_w = py::sum(&powers);
    if power_w <= 0.0 || own.iter().all(|rates| *rates == common) {
        return common;
    }
    let pooled = common
        .iter()
        .map(|&level| {
            let parts: Vec<f64> = powers
                .iter()
                .zip(&own)
                .map(|(&power, rates)| {
                    // `max((r for r in rates if r <= level), default=0.0)` of ascending rates.
                    power
                        * rates
                            .iter()
                            .copied()
                            .rfind(|&rate| rate <= level)
                            .unwrap_or(0.0)
                })
                .collect();
            py::sum(&parts) / power_w
        })
        .filter(|&rate| rate > 0.0)
        .collect();
    ascending(pooled)
}

impl<'a> ElectricDevices<'a> {
    /// Append the model and fixed load of one scheduled appliance.
    pub fn add_appliance(&mut self, id: String, input: ApplianceInput<'a>) {
        let model = &input.model;
        self.appliances.push(ApplianceParams {
            run_energy_wh: model.run_energy_wh.clone(),
            pinned_load_wh: model.run_in_progress().then(|| model.pinned_load.clone()),
        });
        self.appliance_ids.push(id);
        self.appliance_inputs.push(input);
    }
}

/// The module of the reference that logs the messages of the resolver.
const MODULE: &str = "optimization.request.devices";

use crate::forecast::MAX_FORECAST_SLOTS;
use crate::grid::{TimeGrid, add_seconds};
use crate::{Error, Result};
use eos_appliance::appliancescheduling::ApplianceSettings;
use eos_devsettings::batterysettings::BatteryDevice;
use eos_devsettings::common::{field, float_of};
use eos_devsettings::devicemeasurement::MeasurementSource;
use eos_devsettings::invertersettings::InverterDevice;
use eos_devsettings::profile::{BatteryProfileStore, InverterProfileStore};
use eos_numeric::{py, pyfmt::float_repr};
use eos_objective::fullcharge::{self, SampleValue};
use eos_objective::reserve::{
    MarginBattery, ReservePercent, ReserveWindow, default_reserve_time_windows,
    reserve_load_margin_wh, reserve_targets, reserve_window_percent,
};
use eos_pydantic::value::{ModelInstance, Value};
use eos_time::datetime::{DateTime, Units};
use eos_time::timedelta::Num;
use eos_timewindow::configabc::{TimeWindowSequence, ValueTimeWindow};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

mod appliances;

/// One row of `measurement.key_to_lists(dropna=False)`. Missing records differ from NaN.
pub type Reading = (DateTime, Option<f64>);

/// The measurement calls of `DeviceResolver`, bound to the run's observation.
pub trait Measurements: MeasurementSource {
    /// Read a half-open range, keeping equal timestamps in report order.
    ///
    /// # Errors
    /// The measurement channel's exception.
    fn history(&self, key: &str, start: &DateTime, end: &DateTime) -> Result<Vec<Reading>>;
}

/// `latest_value` ignores missing and future rows. The first equal timestamp wins.
///
/// # Errors
/// A timestamp outside the calendar.
pub fn latest_value(rows: &[Reading], observation: &DateTime) -> Result<Option<(f64, f64)>> {
    let now = observation.timestamp()?;
    let mut latest = None;
    for (date, v) in rows {
        if let Some(value) = v {
            let time = date.timestamp()?;
            if time <= now && latest.is_none_or(|(t, _)| time > t) {
                latest = Some((time, *value));
            }
        }
    }
    Ok(latest)
}

/// A validated battery or vehicle and the settings used outside its operating point.
pub struct Storage {
    /// Profile and electrical limits.
    pub device: BatteryDevice,
    /// Levels for the search.
    pub search: BatterySearchSettings,
    /// Earliest vehicle charge.
    pub charge_start: Option<DateTime>,
    /// Absolute departure.
    pub deadline: Option<DateTime>,
    /// Vehicle charge duration.
    pub duration_h: Option<f64>,
    /// Vehicle SoC value steps.
    pub value_steps: Vec<(f64, f64)>,
    /// Default reserve level in percent.
    pub reserve: Option<f64>,
    /// `reserve_mode == "load_margin"`: the reserve is a margin on the load forecast.
    pub load_margin: bool,
    /// Reserve time windows with optional individual levels.
    pub windows: Option<TimeWindowSequence<ValueTimeWindow>>,
    /// External completion counter if enabled.
    pub counter: Option<String>,
    /// Allow enforced full charge from the grid.
    pub allow_grid: bool,
    /// Expected duration of a full charge.
    pub hold_hours: Option<f64>,
    /// Maximum duration of a full charge.
    pub max_hold_hours: f64,
}

impl Storage {
    /// Read a validated `BatteriesCommonSettings` instance.
    ///
    /// # Errors
    /// A device setting outside the supported numeric range.
    pub fn new(model: &ModelInstance, store: Arc<dyn BatteryProfileStore>) -> Result<Self> {
        let device = BatteryDevice::new(model, store).map_err(|e| Error::of(&e))?;
        let get = |key| field(model, key);
        let flag = |key| matches!(get(key), Value::Bool(true));
        let rates = |key| match get(key) {
            Value::List(items) | Value::Tuple(items) => {
                Some(items.iter().filter_map(float_of).collect())
            }
            _ => None,
        };
        let counter =
            (get("full_charge_completion").as_str_like() == Some("measurement")).then(|| {
                get("full_charge_completed_measurement_key")
                    .as_str_like()
                    .filter(|s| !s.is_empty())
                    .map_or_else(
                        || format!("{}-full-charge-completed", device.settings.device_id),
                        str::to_owned,
                    )
            });
        let mut value_steps = Vec::new();
        if let Value::List(steps) = get("soc_value_steps") {
            for pair in steps {
                if let Value::Tuple(p) | Value::List(p) = pair
                    && let [soc, value] = p.as_slice()
                    && let (Some(x), Some(y)) = (float_of(soc), float_of(value))
                {
                    value_steps.push((x, y));
                }
            }
        }
        Ok(Self {
            device,
            search: BatterySearchSettings {
                discharge_rates: rates("discharge_rates"),
                adapter_supports_discharge_limit: flag("adapter_supports_discharge_limit"),
                grid_export_rates: rates("grid_export_rates"),
                pv_charge_switchable: flag("pv_charge_switchable"),
                adapter_supports_pv_charge_limit: flag("adapter_supports_pv_charge_limit"),
            },
            charge_start: eos_pydantic_time::objects::as_datetime(get("charge_start_datetime"))
                .cloned(),
            deadline: eos_pydantic_time::objects::as_datetime(get("min_soc_deadline_datetime"))
                .cloned(),
            windows: crate::appliances::windows(get("reserve_soc_time_windows"))?
                .map(|w| {
                    w.to_reserve_windows()
                        .ok_or_else(|| Error::value("Invalid reserve windows."))
                })
                .transpose()?,
            duration_h: float_of(get("min_soc_max_duration_h")),
            value_steps,
            reserve: float_of(get("reserve_soc_percentage")),
            load_margin: get("reserve_mode").as_str_like() == Some("load_margin"),
            counter,
            allow_grid: flag("full_charge_allow_grid"),
            hold_hours: float_of(get("full_charge_hold_hours")),
            max_hold_hours: float_of(get("full_charge_max_hold_hours")).unwrap_or(12.0),
        })
    }
    fn id(&self) -> &str {
        &self.device.settings.device_id
    }
}

/// An inverter with its configured battery link.
pub struct Inverter {
    /// The validated inverter with its profile store.
    pub device: InverterDevice,
    /// `battery_id`, absent on a PV-only inverter.
    pub battery_id: Option<String>,
}
impl Inverter {
    /// Read an `InverterCommonSettings` instance.
    #[must_use]
    pub fn new(model: &ModelInstance, store: Arc<dyn InverterProfileStore>) -> Self {
        Self {
            device: InverterDevice::new(model, store),
            battery_id: field(model, "battery_id").as_str_like().map(str::to_owned),
        }
    }
}

/// `HomeApplianceCommonSettings` and its optional channel overrides.
pub struct Appliance<'a> {
    /// Scheduling model including its time windows.
    pub settings: &'a dyn ApplianceSettings,
    /// Run start timestamp channel.
    pub run_started_key: Option<String>,
    /// Completed cycles channel.
    pub completed_key: Option<String>,
}

/// `configured_devices` groups in configuration order.
#[derive(Default)]
pub struct Devices<'a> {
    /// Stationary batteries.
    pub batteries: Vec<Storage>,
    /// Vehicles.
    pub vehicles: Vec<Storage>,
    /// PV and hybrid inverters.
    pub inverters: Vec<Inverter>,
    /// Shiftable loads.
    pub appliances: Vec<Appliance<'a>>,
    /// Group maxima for batteries, vehicles, inverters, appliances.
    pub maxima: [Option<usize>; 4],
}

/// `PlanningRequest.soc` and `vehicle_available`.
#[derive(Default)]
pub struct Observations {
    /// Initial SoC overrides in percent.
    pub soc: BTreeMap<String, f64>,
    /// Plug-in mask from the run slot on.
    pub vehicle_available: BTreeMap<String, Vec<bool>>,
}

/// Python `sorted(unknown)` in a request error.
pub(crate) fn unknown_ids<'a>(
    ids: impl Iterator<Item = &'a String>,
    known: impl Fn(&str) -> bool,
) -> Option<String> {
    let mut unknown: Vec<_> = ids.filter(|id| !known(id)).collect();
    unknown.sort();
    (!unknown.is_empty()).then(|| {
        format!(
            "[{}]",
            unknown
                .iter()
                .map(|id| eos_time::pystr::repr(id))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

impl Devices<'_> {
    /// Check maxima and IDs across all five groups, including disabled heat sources.
    ///
    /// # Errors
    /// The configuration errors of `configured_devices`.
    pub fn check(&self, heat_ids: &[&str], runtime: &Observations) -> Result<()> {
        let groups = [
            ("batteries", self.batteries.len()),
            ("electric_vehicles", self.vehicles.len()),
            ("inverters", self.inverters.len()),
            ("home_appliances", self.appliances.len()),
        ];
        for ((name, count), limit) in groups.into_iter().zip(self.maxima) {
            if let Some(maximum) = limit
                && count > maximum
            {
                return Err(Error::value(format!(
                    "devices.{name} exceeds configured maximum {maximum}."
                )));
            }
        }
        let mut seen = HashSet::new();
        let ids = self
            .batteries
            .iter()
            .chain(&self.vehicles)
            .map(Storage::id)
            .chain(
                self.inverters
                    .iter()
                    .map(|i| i.device.settings.device_id.as_str()),
            )
            .chain(self.appliances.iter().map(|a| a.settings.device_id()))
            .chain(heat_ids.iter().copied());
        for id in ids {
            if !seen.insert(id) {
                return Err(Error::value(
                    "Configured device IDs must be unique across device groups.",
                ));
            }
        }
        if let Some(ids) = unknown_ids(runtime.soc.keys(), |id| {
            self.batteries
                .iter()
                .chain(&self.vehicles)
                .any(|s| s.id() == id)
        }) {
            return Err(Error::value(format!(
                "SoC supplied for unconfigured devices: {ids}."
            )));
        }
        if let Some(ids) = unknown_ids(runtime.vehicle_available.keys(), |id| {
            self.vehicles.iter().any(|s| s.id() == id)
        }) {
            return Err(Error::value(format!(
                "Plug-in times supplied for unconfigured vehicles: {ids}."
            )));
        }
        Ok(())
    }
}

/// `DeviceResolver` for one run. Operating point log messages are separate from solution warnings.
pub struct DeviceResolver<'r> {
    /// Grid of the run.
    pub grid: &'r TimeGrid,
    /// Runtime observations.
    pub runtime: &'r Observations,
    /// Measurement history and profile measurements.
    pub measurements: &'r dyn Measurements,
    /// Maximum SoC age.
    pub max_age_seconds: i64,
    /// Prices used when refilling a reserve.
    pub prices: Option<&'r [f64]>,
    /// Non-fatal diagnostics of profile resolution.
    pub log: &'r mut Vec<String>,
}

fn warn(warnings: &mut Vec<PlanningWarning>, id: &str, code: &str, message: String) {
    warnings.push(PlanningWarning::new(code, message, vec![id.to_owned()]));
}

impl DeviceResolver<'_> {
    fn history(&self, key: &str, start: &DateTime) -> Result<Vec<Reading>> {
        let end = add_seconds(&self.grid.observation, 1)?;
        match self.measurements.history(key, start, &end) {
            Err(e) if e.class == "KeyError" => Ok(vec![]),
            other => other,
        }
    }
    fn soc(
        &self,
        storage: &Storage,
        vehicle: bool,
        warnings: &mut Vec<PlanningWarning>,
    ) -> Result<f64> {
        let id = storage.id();
        if let Some(soc) = self.runtime.soc.get(id) {
            if !(0.0..=100.0).contains(soc) {
                return Err(Error::value(format!(
                    "SoC for {id} must be between 0 and 100."
                )));
            }
            return Ok(*soc);
        }
        let now = &self.grid.observation;
        let age = self.max_age_seconds;
        let start = add_seconds(
            now,
            age.checked_neg()
                .ok_or_else(|| Error::undefined("measurement age"))?,
        )?;
        let sample = self
            .measurements
            .history(
                &storage.device.measurement_keys().soc_factor,
                &start,
                &add_seconds(now, 1)?,
            )
            .and_then(|rows| latest_value(&rows, now));
        let cause = match sample {
            Ok(Some((date, v)))
                if now.timestamp()? - date <= age as f64 && (0.0..=1.0).contains(&v) =>
            {
                return Ok(v * 100.0);
            }
            Ok(Some(_)) => "Invalid or stale SoC factor".into(),
            Ok(None) => "No SoC record".into(),
            Err(e) if e.class == "KeyError" => "no measurement channel".into(),
            Err(e) if e.is_value_error() => e.message,
            Err(e) => return Err(e),
        };
        warn(
            warnings,
            id,
            if vehicle {
                "vehicle_soc_missing"
            } else {
                "battery_soc_missing"
            },
            format!(
                "No usable fresh state of charge for {id}; it is planned as 0 % (not a measurement): {cause}."
            ),
        );
        Ok(0.0)
    }

    fn samples(&self, key: &str, start: &DateTime) -> Result<Vec<fullcharge::Sample>> {
        Ok(self
            .history(key, start)?
            .into_iter()
            .map(|(dt, v)| (dt, v.map_or(SampleValue::None, SampleValue::Float)))
            .collect())
    }

    fn hold(&self, s: &Storage, detect: i64, soc: f64) -> Result<(Option<DateTime>, Option<f64>)> {
        if soc < detect as f64 {
            return Ok((None, s.hold_hours));
        }
        let now = &self.grid.observation;
        let seconds = |hours: f64| {
            py::round(hours * 3600.0)
                .filter(|v| *v >= 0)
                .ok_or_else(|| Error::undefined("full charge duration"))
        };
        let start = add_seconds(now, -seconds(s.max_hold_hours + 1.0)?)?;
        let history = self.samples(&s.device.measurement_keys().soc_factor, &start)?;
        let began = fullcharge::full_charge_hold_start(&history, now, Num::Int(detect))?
            .unwrap_or_else(|| now.clone());
        let held = (now.timestamp()? - began.timestamp()?) / 3600.0;
        if held >= s.max_hold_hours {
            eos_log::error!(
                MODULE,
                "Full charge of {} held for {held:.1} h without an increase of {}; no longer \
                 holding it (full_charge_max_hold_hours = {} h).",
                s.id(),
                s.counter.as_deref().unwrap_or_default(),
                float_repr(s.max_hold_hours)
            );
            return Ok((None, None));
        }
        let limit = add_seconds(&began, seconds(s.max_hold_hours)?)?;
        let remaining = s.hold_hours.map(|h| py::max(h - held, 0.0));
        let until = add_seconds(now, seconds(remaining.unwrap_or(0.0))?)?;
        Ok((
            Some(if until.timestamp()? > limit.timestamp()? {
                limit
            } else {
                until
            }),
            remaining,
        ))
    }

    fn full_charge(
        &self,
        s: &Storage,
        unit: &mut StorageParams,
    ) -> Result<Option<FullChargeTarget>> {
        let policy = s.device.resolve_full_charge().map_err(|e| Error::of(&e))?;
        let Some(days) = policy.interval_days else {
            return Ok(None);
        };
        let grid = self.grid;
        let now = &grid.observation;
        let since = |extra: f64| {
            now.subtract(&Units {
                days: Num::Float(days.ceil() + extra),
                ..Units::default()
            })
        };
        let history = self.samples(&s.device.measurement_keys().soc_factor, &since(0.0)?)?;
        let interval = Num::Float(days);
        let deadline = if let Some(key) = &s.counter {
            let samples = self.samples(key, &since(1.0)?)?;
            match fullcharge::completion_counter_deadline(&samples, now, interval)? {
                Some(dt) => Some(dt),
                None => {
                    eos_log::warning!(
                        MODULE,
                        "No readings of the full charge completion counter {key} of {}; \
                         counting the interval from the oldest state of charge sample.",
                        s.id()
                    );
                    fullcharge::full_charge_deadline(&history, now, interval, Num::Int(101))?
                }
            }
        } else {
            fullcharge::full_charge_deadline(
                &history,
                now,
                interval,
                Num::Int(policy.detect_percentage),
            )?
        };
        let Some(deadline) = deadline else {
            eos_log::warning!(
                MODULE,
                "No state of charge history for {}; cannot schedule its periodic full charge.",
                s.id()
            );
            return Ok(None);
        };
        if deadline.timestamp()? > grid.slot_start(grid.control_slots)?.timestamp()? {
            return Ok(None);
        }
        let target = policy.soc_percentage as f64;
        unit.max_soc_pct = py::max(unit.max_soc_pct, target);
        let text = |moment: &DateTime| moment.str().map_err(|e| Error::of(&e));
        if !s.allow_grid {
            eos_log::info!(
                MODULE,
                "Periodic full charge of {} to {}% due by {}; PV surplus only.",
                s.id(),
                policy.soc_percentage,
                text(&deadline)?
            );
            return Ok(None);
        }
        let enforced = fullcharge::enforced_full_charge_deadline(&deadline, now)?;
        eos_log::info!(
            MODULE,
            "Periodic full charge of {} to {}% due by {}; enforced by {}.",
            s.id(),
            policy.soc_percentage,
            text(&deadline)?,
            text(&enforced)?
        );
        let mut full = FullChargeTarget::new(
            target,
            grid.slot_of(&enforced, false)?.clamp(0, grid.control_slots),
        );
        if s.counter.is_some() {
            let (until, remaining) =
                self.hold(s, policy.detect_percentage, unit.initial_soc_pct)?;
            let slots = |seconds: f64| {
                ((seconds / grid.interval_seconds as f64 - 1e-9).ceil() as i64)
                    .min(grid.control_slots)
            };
            full.hold_slots = slots(remaining.unwrap_or(0.0) * 3600.0);
            if let Some(end) = until {
                eos_log::info!(
                    MODULE,
                    "Holding the full charge of {} until {} at the earliest; waiting for {} to \
                     increase.",
                    s.id(),
                    text(&end)?,
                    s.counter.as_deref().unwrap_or_default()
                );
                unit.full_charge_hold_slots =
                    slots(end.timestamp()? - grid.start.timestamp()?).max(1);
            }
        }
        Ok(Some(full))
    }

    /// `_load_margin`: the load per control slot that stands for the reserve of a battery
    /// \[Wh\] (`reserve_mode = "load_margin"`). Empty without a reserve or without a reserve
    /// window that begins after the run in the control horizon. The debug message of the
    /// reference is not logged: the log of the resolver holds warnings.
    fn load_margin(&self, s: &Storage, unit: &StorageParams) -> Result<Vec<f64>> {
        let valued = s.windows.as_ref().is_some_and(|sequence| {
            sequence
                .windows
                .iter()
                .any(|window| window.reserve_value().is_some())
        });
        if s.reserve.is_none() && !valued {
            return Ok(Vec::new());
        }
        let g = self.grid;
        let battery = MarginBattery {
            reserve_percent: s.reserve,
            min_soc_percent: unit.min_soc_pct,
            max_soc_percent: unit.max_soc_pct,
            capacity_wh: unit.capacity_wh,
        };
        let interval = Num::Int(g.interval_seconds);
        let fraction = g.first_slot_fraction()?;
        // `windows or default_reserve_time_windows()`: an empty schedule selects the default.
        let margin = if let Some(windows) = s.windows.as_ref().filter(|w| !w.is_empty()) {
            reserve_load_margin_wh(
                windows,
                &battery,
                &g.start,
                0,
                g.control_slots,
                interval,
                fraction,
            )
        } else {
            let windows = default_reserve_time_windows().map_err(|e| Error::of(&e))?;
            reserve_load_margin_wh(
                &windows,
                &battery,
                &g.start,
                0,
                g.control_slots,
                interval,
                fraction,
            )
        }
        .map_err(|e| Error::of(&e))?;
        if !margin.iter().any(|&value| value > 0.0) {
            return Ok(Vec::new());
        }
        Ok(margin)
    }

    fn reserve(&self, s: &Storage, unit: &mut StorageParams) -> Result<Option<ReserveTargets>> {
        let g = self.grid;
        let interval = Num::Int(g.interval_seconds);
        // Python's `windows or default_reserve_time_windows()` uses the
        // sequence length, so an explicit empty schedule also selects defaults.
        let values = if let Some(windows) = s.windows.as_ref().filter(|w| !w.is_empty()) {
            reserve_window_percent(windows, s.reserve, &g.start, 0, g.control_slots, interval)
        } else if s.reserve.is_some() {
            let windows = default_reserve_time_windows().map_err(|e| Error::of(&e))?;
            reserve_window_percent(&windows, s.reserve, &g.start, 0, g.control_slots, interval)
        } else {
            return Ok(None);
        }
        .map_err(|e| Error::of(&e))?;
        let active: Vec<_> = values.iter().map(Option::is_some).collect();
        if !active.contains(&true) {
            return Ok(None);
        }
        let levels = values
            .into_iter()
            .map(|value| {
                value.map_or(0.0, |x| {
                    py::min(py::max(x, unit.min_soc_pct), unit.max_soc_pct)
                })
            })
            .collect();
        let targets = reserve_targets(
            &ReservePercent::PerSlot(levels),
            &active,
            unit.initial_soc_pct,
            self.prices,
            unit.charging_efficiency * unit.discharging_efficiency,
        )
        .map_err(|e| Error::of(&e))?;
        unit.discharge_floor_pct = Some(targets.floor_percent.clone());
        Ok(Some(targets))
    }

    fn vehicle(
        &self,
        s: &Storage,
        unit: &mut StorageParams,
        minimum: i64,
        warnings: &mut Vec<PlanningWarning>,
    ) -> Result<VehicleTarget> {
        let id = s.id();
        let grid = self.grid;
        let slots = grid.control_slots;
        let window = self.runtime.vehicle_available.get(id);
        if let Some(w) = window
            && w.len() != slots as usize
        {
            return Err(Error::value(format!(
                "Plug-in times of {id} need {slots} values (one per slot), got {}.",
                w.len()
            )));
        }
        let now = grid.observation.timestamp()?;
        let mut target = VehicleTarget::new(minimum as f64);
        target.value_steps.clone_from(&s.value_steps);
        let mut adjusted = |effect: &str, cause: String| {
            warn(
                warnings,
                id,
                "vehicle_deadline_adjusted",
                format!("The target of {id} {effect}: {cause}."),
            )
        };
        if let Some(start) = &s.charge_start
            && start.timestamp()? > now
        {
            let first = grid.slot_of(start, true)?;
            unit.available = Some(
                (0..slots)
                    .map(|i| i >= first && window.is_none_or(|w| w.get(i as usize) == Some(&true)))
                    .collect(),
            );
            let mut deadlines = Vec::new();
            if let Some(moment) = &s.deadline {
                deadlines.push((moment.timestamp()? - now, moment.isoformat(' ')?));
            }
            if let Some(h) = s.duration_h {
                deadlines.push((h * 3600.0, format!("{} h from now", float_repr(h))));
            }
            if let Some((seconds, deadline)) = deadlines
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
                && seconds <= start.timestamp()? - now + 1e-3
            {
                adjusted(
                    "applies at the end of the horizon",
                    format!(
                        "its deadline ({deadline}) is not after its charge start ({})",
                        start.isoformat(' ')?
                    ),
                );
                return Ok(target);
            }
        } else {
            unit.available = window.cloned();
        }
        let effect = "is charged as early as possible";
        let mut slot = slots;
        if let Some(moment) = &s.deadline {
            if moment.timestamp()? < now {
                adjusted(
                    effect,
                    format!("its deadline ({}) has passed", moment.isoformat(' ')?),
                );
            }
            slot = grid.slot_of(moment, false)?;
        }
        if let Some(h) = s.duration_h {
            if h * 3600.0 < grid.interval_seconds as f64 {
                adjusted(
                    effect,
                    format!(
                        "its deadline ({} h) is shorter than one slot ({} s)",
                        float_repr(h),
                        grid.interval_seconds
                    ),
                );
            }
            // From now on, not from the start of slot 0: the slots count from there.
            let elapsed = now - grid.start.timestamp()?;
            let end = elapsed + h * 3600.0;
            slot = slot.min((end / grid.interval_seconds as f64 + 1e-9).floor() as i64);
        }
        slot = slot.max(1);
        target.deadline_slot = (slot < slots).then_some(slot);
        Ok(target)
    }

    /// `DeviceResolver.resolve`: resolve in configuration order, checking links before scheduling.
    ///
    /// # Errors
    /// Invalid limits, profiles, observations, inverter connections or appliance settings.
    pub fn resolve<'a>(
        &mut self,
        devices: &Devices<'a>,
        heat_ids: &[&str],
    ) -> Result<ElectricDevices<'a>> {
        devices.check(heat_ids, self.runtime)?;
        if !(1..=MAX_FORECAST_SLOTS as i64).contains(&self.grid.control_slots) {
            return Err(Error::undefined("control horizon outside supported grid"));
        }
        let mut d = ElectricDevices::default();
        for (group, vehicle) in [(&devices.batteries, false), (&devices.vehicles, true)] {
            for s in group {
                let mut errors = vec![];
                let (params, tables) = s
                    .device
                    .resolve_current_operating_parameters_or_defaults(
                        self.measurements,
                        true,
                        vehicle,
                        self.log,
                        &mut errors,
                    )
                    .map_err(|e| Error::of(&e))?;
                self.log.extend(errors);
                let soc = self.soc(s, vehicle, &mut d.warnings)?;
                let mut unit = s
                    .device
                    .to_storage_params(Some(&params), tables, soc, vehicle, self.log)
                    .map_err(|e| Error::of(&e))?;
                if vehicle {
                    d.vehicle_targets.push(Some(self.vehicle(
                        s,
                        &mut unit,
                        params.min_soc_percentage,
                        &mut d.warnings,
                    )?));
                    d.vehicles.push(unit);
                    d.vehicle_ids.push(s.id().into());
                } else {
                    d.full_charge_targets.push(self.full_charge(s, &mut unit)?);
                    if s.load_margin {
                        // The reserve is consumption the forecast may miss: no floor, no
                        // target.
                        let margin = self.load_margin(s, &unit)?;
                        if d.load_margin_wh.is_empty() {
                            d.load_margin_wh = margin;
                        } else {
                            // `zip` of the reference: both have a value per control slot.
                            for (held, value) in d.load_margin_wh.iter_mut().zip(&margin) {
                                *held += value;
                            }
                        }
                        d.reserve_targets.push(None);
                    } else {
                        d.reserve_targets.push(self.reserve(s, &mut unit)?);
                    }
                    d.batteries.push(unit);
                    d.battery_ids.push(s.id().into());
                    d.battery_settings.push(s.search.clone());
                }
            }
        }
        let mut names = vec![];
        let mut amounts = vec![];
        for ((id, unit), target) in d
            .vehicle_ids
            .iter()
            .zip(&d.vehicles)
            .zip(&d.vehicle_targets)
        {
            if let Some((_, amount)) = target.as_ref().and_then(|t| t.value_steps.first()) {
                names.push(format!("devices.electric_vehicles.{id}.soc_value_steps"));
                amounts.push(unit.capacity_wh / 1000.0 * amount);
            }
        }
        if !py::sum(&amounts).is_finite() {
            return Err(Error::value(format!(
                "{}: the amounts are too large for the capacity of the vehicles. Check them and the capacities (profile_adjustment.nominal_capacity_wh or the battery profile).",
                names.join(", ")
            )));
        }
        let mut attached = HashSet::new();
        for inverter in &devices.inverters {
            let id = &inverter.device.settings.device_id;
            let index = if let Some(bat) = &inverter.battery_id {
                let pos = d.battery_ids.iter().position(|v| v == bat).ok_or_else(|| {
                    Error::value(format!(
                        "Inverter {id} refers to battery {}, which is not configured in \
                        devices.batteries.",
                        eos_time::pystr::repr(bat)
                    ))
                })?;
                if !attached.insert(bat) {
                    return Err(Error::value(format!(
                        "Battery {bat} has more than one inverter."
                    )));
                }
                Some(pos)
            } else {
                None
            };
            let mut errors = vec![];
            let params = inverter
                .device
                .resolve_current_operating_parameters_or_defaults(
                    self.measurements,
                    true,
                    self.log,
                    &mut errors,
                )
                .map_err(|e| Error::of(&e))?;
            self.log.extend(errors);
            if params.max_power_w == 0.0 {
                warn(
                    &mut d.warnings,
                    id,
                    "inverter_no_power",
                    format!(
                        "The profile of inverter {id} allows no power at its ambient temperature. It is planned with 0 W AC power: its own battery is planned without discharging and without grid charging. The plan does not lock the battery. Other inverters and their batteries are planned as usual."
                    ),
                );
            }
            d.inverters.push(
                inverter
                    .device
                    .to_inverter_params(Some(&params), index)
                    .map_err(|e| Error::of(&e))?,
            );
            d.inverter_ids.push(id.clone());
        }
        if d.inverters.is_empty() {
            return Err(Error::value(
                "Configure an inverter to model PV and grid energy flows.",
            ));
        }
        if let Some(id) = d.battery_ids.iter().find(|id| !attached.contains(*id)) {
            return Err(Error::value(format!(
                "Battery {id} has no inverter: set battery_id of an inverter to it."
            )));
        }
        for a in &devices.appliances {
            if let Some(input) = self.appliance(a, devices.appliances.len(), &mut d.warnings)? {
                d.add_appliance(a.settings.device_id().into(), input);
            }
        }
        d.charge_rates = pooled_charge_rates(&d.batteries);
        Ok(d)
    }
}
