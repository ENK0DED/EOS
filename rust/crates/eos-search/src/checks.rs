//! Which control values a plan may contain: the check and the repair of a plan.
//!
//! Port of `akkudoktoreos/optimization/search/checks.py`. [`check_plan`] returns every
//! violation of the allowed values; the search never outputs a plan with one.
//! [`repair_plan`] maps any plan onto the allowed values (used for start plans).

use eos_kernel::{Plan, PlanningProblem, simulate};
use eos_models::thermal::{ELECTRIC_LIMIT_TOLERANCE_W, RUN_TOLERANCE_W, clip_heat_plan};
use eos_numeric::np;

use crate::actions::{
    ac_charge_possible, export_possible, held_action, held_slots, normalize_discharge,
    planned_levels, pv_limit_possible, row, row_mut,
};
use crate::error::{Error, tuple_item};
use crate::settings::{SearchSettings, SearchSpace, signed};

/// Tolerance of a control value against its level.
pub const TOLERANCE: f64 = 1e-9;
/// Tolerance of a heat power \[W\].
pub const THERMAL_TOLERANCE_W: f64 = 1e-6;

/// One value of a plan that is not allowed.
///
/// Port of the frozen dataclass `checks.py:Violation`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Violation {
    /// `"battery"`, `"vehicle"`, `"thermal"` or `"appliance"`.
    pub device: String,
    /// Index of the device.
    pub index: i64,
    /// Slot (or cycle for an appliance) of the value.
    pub slot: i64,
    /// What is wrong.
    pub reason: String,
}

impl Violation {
    fn new(device: &str, index: usize, slot: usize, reason: &str) -> Self {
        Self {
            device: device.to_owned(),
            index: signed(index),
            slot: signed(slot),
            reason: reason.to_owned(),
        }
    }
}

/// Returns the allowed grid charge levels, discharge ceilings and export levels of a
/// battery, each with 0 first.
///
/// Port of `checks.py:_allowed_levels`.
fn allowed_levels(
    problem: &PlanningProblem,
    settings: &SearchSettings,
    battery: usize,
) -> Result<[Vec<f64>; 3], Error> {
    let unit = tuple_item(&problem.batteries, battery)?;
    let grid = if ac_charge_possible(problem, battery) {
        planned_levels(problem, unit)?
    } else {
        Vec::new()
    };
    let discharge = if unit.max_discharge_power_w > 0.0 {
        settings.discharge_levels_of(battery)
    } else {
        Vec::new()
    };
    let export = if export_possible(problem, battery)? {
        settings.export_levels_of(battery)
    } else {
        Vec::new()
    };
    let with_zero = |levels: Vec<f64>| {
        let mut all = Vec::with_capacity(levels.len() + 1);
        all.push(0.0);
        all.extend(levels);
        all
    };
    Ok([with_zero(grid), with_zero(discharge), with_zero(export)])
}

/// Returns the distances of a value to the levels: `np.abs(values[:, None] - levels)`.
fn distances(value: f64, levels: &[f64]) -> Vec<f64> {
    levels.iter().map(|&level| (value - level).abs()).collect()
}

/// Returns where `values` equals one of `levels`.
///
/// Port of `checks.py:_on_levels`: `np.min` of the distances, so a NaN distance makes the
/// value not equal to any level.
///
/// # Errors
///
/// numpy's `ValueError` of the minimum along an empty axis for no levels, also for no
/// values.
pub fn on_levels(values: &[f64], levels: &[f64]) -> Result<Vec<bool>, Error> {
    if levels.is_empty() {
        return Err(Error::value(
            "zero-size array to reduction operation minimum which has no identity",
        ));
    }
    Ok(values
        .iter()
        .map(|&value| np::min(&distances(value, levels)).is_some_and(|least| least <= TOLERANCE))
        .collect())
}

/// Returns `np.argmin` of floats: the first least value, or the first NaN.
pub(crate) fn argmin(values: &[f64]) -> usize {
    let mut best = 0;
    for (index, &value) in values.iter().enumerate() {
        if value.is_nan() {
            return index;
        }
        if value < values[best] {
            best = index;
        }
    }
    best
}

/// Returns `values` moved to the nearest level (the lower one on a tie).
///
/// Port of `checks.py:_snap`: `np.argmin` of the distances, the first level of equal
/// distance and the first level of a NaN distance (level 0 for a NaN value).
///
/// # Errors
///
/// numpy's `ValueError` of `argmin` along an empty axis for no levels, also for no values.
pub fn snap(values: &[f64], levels: &[f64]) -> Result<Vec<f64>, Error> {
    if levels.is_empty() {
        return Err(Error::value("attempt to get argmin of an empty sequence"));
    }
    Ok(values
        .iter()
        .map(|&value| levels[argmin(&distances(value, levels))])
        .collect())
}

/// Returns where a slot of a held full charge does not carry the held action.
///
/// Port of `checks.py:_hold_broken`.
fn hold_broken(
    problem: &PlanningProblem,
    battery: usize,
    grid: &[f64],
    discharge: &[f64],
    pv: &[f64],
    export: &[f64],
) -> Result<Vec<bool>, Error> {
    let mut broken = vec![false; grid.len()];
    let hold = held_slots(problem, battery)?;
    if hold > 0 {
        let wanted = held_action(problem, battery)?;
        for slot in 0..hold {
            broken[slot] = !((grid[slot] - wanted[0]).abs() <= TOLERANCE
                && (discharge[slot] - wanted[1]).abs() <= TOLERANCE
                && (pv[slot] - wanted[2]).abs() <= TOLERANCE
                && (export[slot] - wanted[3]).abs() <= TOLERANCE);
        }
    }
    Ok(broken)
}

/// Appends a violation for every slot where `bad` holds, in slot order.
fn report(found: &mut Vec<Violation>, device: &str, index: usize, reason: &str, bad: &[bool]) {
    found.extend(
        bad.iter()
            .enumerate()
            .filter(|&(_, &bad)| bad)
            .map(|(slot, _)| Violation::new(device, index, slot, reason)),
    );
}

/// Returns the start of a cycle of an appliance: numpy's `IndexError` for a cycle the plan
/// has no entry for.
fn start_of(starts: &[i64], cycle: usize) -> Result<i64, Error> {
    starts
        .get(cycle)
        .copied()
        .ok_or_else(|| Error::numpy_index(signed(cycle), 0, starts.len()))
}

/// Returns the row of the appliance starts of an appliance: numpy's `IndexError` for one
/// the plan has no row for.
fn starts_of(plan: &Plan, appliance: usize) -> Result<&[i64], Error> {
    let rows = plan.appliance_starts.shape()[0];
    if appliance >= rows {
        return Err(Error::numpy_index(signed(appliance), 0, rows));
    }
    Ok(row(&plan.appliance_starts, appliance))
}

/// Returns all violations of the allowed control values (empty for a valid plan).
///
/// Port of `checks.py:check_plan`. `space` and `settings` of `None` are the defaults of the
/// reference ([`SearchSpace::anywhere`], [`SearchSettings::default`]). The violations come
/// device by device, per battery reason by reason in the order of the reference; a heat
/// the simulation cannot take ends the check before the simulation.
///
/// # Errors
///
/// What [`Plan::validate`], [`simulate`] and the level lists return;
/// `RuntimeError("The simulation did not return results for the thermal devices.")` if the
/// simulation omits the thermal results.
pub fn check_plan(
    problem: &PlanningProblem,
    plan: &Plan,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
) -> Result<Vec<Violation>, Error> {
    let default_space;
    let space = match space {
        Some(space) => space,
        None => {
            default_space = SearchSpace::anywhere(problem)?;
            &default_space
        }
    };
    let default_settings;
    let settings = match settings {
        Some(settings) => settings,
        None => {
            default_settings = SearchSettings::default();
            &default_settings
        }
    };
    plan.validate(problem)?;
    let mut found = Vec::new();
    let tariff = &problem.feed_in_tariff_per_wh;

    for battery in 0..problem.batteries.len() {
        let [grid_levels, discharge_levels, export_levels] =
            allowed_levels(problem, settings, battery)?;
        let grid = row(&plan.battery_grid_charge, battery);
        let discharge = row(&plan.battery_discharge_limit, battery);
        let pv = row(&plan.battery_pv_charge, battery);
        let export = row(&plan.battery_export, battery);
        let switchable = settings.pv_switchable_of(battery);
        let limitable = pv_limit_possible(problem, settings, battery)?;
        let pv_ok: Vec<bool> = (0..pv.len())
            .map(|slot| {
                let pv = pv[slot];
                (pv - 1.0).abs() <= TOLERANCE
                    || (switchable && pv.abs() <= TOLERANCE)
                    || (export[slot] > 0.0 && pv.abs() <= TOLERANCE)
                    || (limitable
                        && (0.0..1.0).contains(&pv)
                        && (pv > 0.0 || discharge[slot] > 0.0))
            })
            .collect();
        let export_on = on_levels(export, &export_levels)?;
        let export_ok: Vec<bool> = (0..export.len())
            .map(|slot| export_on[slot] && (export[slot] <= 0.0 || tariff[slot] > 0.0))
            .collect();
        let grid_on = on_levels(grid, &grid_levels)?;
        let discharge_on = on_levels(discharge, &discharge_levels)?;
        let slots = grid.len();
        let each = |test: &dyn Fn(usize) -> bool| -> Vec<bool> { (0..slots).map(test).collect() };
        let checks: [(&str, Vec<bool>); 11] = [
            ("grid charge level not allowed", each(&|s| !grid_on[s])),
            (
                "discharge ceiling not allowed",
                each(&|s| !discharge_on[s] && not_positive(export[s])),
            ),
            ("PV charge value not allowed", each(&|s| !pv_ok[s])),
            ("export level not allowed", each(&|s| !export_ok[s])),
            (
                "grid charging together with discharging",
                each(&|s| grid[s] > 0.0 && discharge[s] > 0.0),
            ),
            (
                "grid charging together with export",
                each(&|s| grid[s] > 0.0 && export[s] > 0.0),
            ),
            (
                "grid charging without PV charging",
                each(&|s| grid[s] > 0.0 && pv[s] < 1.0 - TOLERANCE),
            ),
            (
                "PV charging off together with discharging",
                each(&|s| {
                    pv[s] <= TOLERANCE
                        && discharge[s] > 0.0
                        && not_positive(export[s])
                        && !limitable
                }),
            ),
            (
                "export with PV charging on",
                each(&|s| export[s] > 0.0 && pv[s] > TOLERANCE),
            ),
            (
                "export with a discharge ceiling below 1",
                each(&|s| export[s] > 0.0 && (discharge[s] - 1.0).abs() > TOLERANCE),
            ),
            (
                "full charge hold not kept",
                hold_broken(problem, battery, grid, discharge, pv, export)?,
            ),
        ];
        for (reason, bad) in &checks {
            report(&mut found, "battery", battery, reason, bad);
        }
    }

    // A heat the simulation cannot take is reported before simulating.
    let mut broken = Vec::new();
    for (device, unit) in problem.thermal.iter().enumerate() {
        let unsupported = unit.unsupported_heat(row(&plan.thermal_heat_w, device))?;
        report(
            &mut broken,
            "thermal",
            device,
            "heat not finite or above the table",
            &unsupported,
        );
    }
    if !broken.is_empty() {
        found.extend(broken);
        return Ok(found);
    }
    let result = simulate(problem, plan, 0, None, None, None)?;
    let batteries = problem.batteries.len();
    let available = &problem.kernel_arrays()?.storage_available;
    for (vehicle, unit) in problem.vehicles.iter().enumerate() {
        let charge = row(&plan.vehicle_charge, vehicle);
        let mut levels = vec![0.0];
        levels.extend(planned_levels(problem, unit)?);
        let on = on_levels(charge, &levels)?;
        let bad: Vec<bool> = on.iter().map(|&on| !on).collect();
        report(
            &mut found,
            "vehicle",
            vehicle,
            "charge level not allowed",
            &bad,
        );
        let storage = batteries + vehicle;
        let away: Vec<bool> = (0..charge.len())
            .map(|slot| charge[slot] > 0.0 && available[[storage, slot]] <= 0.0)
            .collect();
        report(&mut found, "vehicle", vehicle, "charging while away", &away);
        let full_wh = unit.max_soc_pct / 100.0 * unit.capacity_wh;
        let full: Vec<bool> = (0..charge.len())
            .map(|slot| charge[slot] > 0.0 && result.soc_wh[[storage, slot]] >= full_wh - 1e-6)
            .collect();
        report(
            &mut found,
            "vehicle",
            vehicle,
            "charging at full state of charge",
            &full,
        );
    }

    for (device, heat_pump) in problem.thermal.iter().enumerate() {
        let heat = row(&plan.thermal_heat_w, device);
        let blocked = heat_pump.blocked();
        let while_blocked: Vec<bool> = (0..heat.len())
            .map(|slot| blocked[slot] && heat[slot] > THERMAL_TOLERANCE_W)
            .collect();
        report(
            &mut found,
            "thermal",
            device,
            "heat while blocked",
            &while_blocked,
        );
        let below: Vec<bool> = heat.iter().map(|&h| h < -THERMAL_TOLERANCE_W).collect();
        report(&mut found, "thermal", device, "heat below zero", &below);
        let Some(thermal) = &result.thermal else {
            return Err(Error::Runtime(
                "The simulation did not return results for the thermal devices.".to_owned(),
            ));
        };
        let electric = row(thermal.electric_wh(), device);
        let hours = heat_pump.slot_hours();
        let limit = heat_pump.max_electric_power_w() + ELECTRIC_LIMIT_TOLERANCE_W;
        let over: Vec<bool> = (0..heat.len())
            .map(|slot| heat[slot] > RUN_TOLERANCE_W && electric[slot] / hours[slot] > limit)
            .collect();
        report(
            &mut found,
            "thermal",
            device,
            "electric power above the limit",
            &over,
        );
    }

    for (index, schedule) in space.appliances.iter().enumerate() {
        let starts = starts_of(plan, index)?;
        let cycles = *tuple_item(&problem.appliance_cycles, index)?;
        let (_, windows) = schedule.runnable(cycles)?; // one window per cycle that runs
        let mut previous: Option<i64> = None;
        for cycle in 0..cycles {
            let start = start_of(starts, cycle)?;
            let Some(window) = windows.get(cycle) else {
                if start >= 0 {
                    found.push(Violation::new(
                        "appliance",
                        index,
                        cycle,
                        "cycle cannot run",
                    ));
                }
                continue;
            };
            if start < 0 {
                found.push(Violation::new("appliance", index, cycle, "cycle not run"));
                continue;
            }
            let allowed = window.iter().any(|&slot| {
                previous.is_none_or(|previous| schedule.starts_after(slot, previous))
                    && slot == start
            });
            if !allowed {
                found.push(Violation::new(
                    "appliance",
                    index,
                    cycle,
                    "start slot not allowed",
                ));
            }
            previous = Some(start);
        }
        for (cycle, &start) in starts.iter().enumerate().skip(cycles) {
            if start >= 0 {
                found.push(Violation::new(
                    "appliance",
                    index,
                    cycle,
                    "start beyond the cycles",
                ));
            }
        }
    }
    Ok(found)
}

/// Returns `not value > 0.0`: also for NaN.
fn not_positive(value: f64) -> bool {
    value.is_nan() || value <= 0.0
}

/// Returns `np.where(mask, yes, no)` per slot into `target`.
fn put_where(target: &mut [f64], mask: &[bool], yes: &[f64], no: &[f64]) {
    for slot in 0..target.len() {
        target[slot] = if mask[slot] { yes[slot] } else { no[slot] };
    }
}

/// Returns `plan` mapped onto the allowed control values.
///
/// Port of `checks.py:repair_plan`. `space` and `settings` of `None` are the defaults of
/// the reference. The result is always a new plan (the reference returns the repaired copy
/// or the plan [`normalize_discharge`] makes of it).
///
/// # Errors
///
/// What [`Plan::validate`], [`clip_heat_plan`], [`simulate`], [`normalize_discharge`] and the
/// level lists return; numpy's `IndexError` for an appliance of the space the plan has no
/// row for and for a cycle without an allowed slot.
pub fn repair_plan(
    problem: &PlanningProblem,
    plan: &Plan,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
) -> Result<Plan, Error> {
    let default_space;
    let space = match space {
        Some(space) => space,
        None => {
            default_space = SearchSpace::anywhere(problem)?;
            &default_space
        }
    };
    let default_settings;
    let settings = match settings {
        Some(settings) => settings,
        None => {
            default_settings = SearchSettings::default();
            &default_settings
        }
    };
    plan.validate(problem)?;
    let mut repaired = plan.copy();
    for (device, heat_pump) in problem.thermal.iter().enumerate() {
        let clipped = clip_heat_plan(heat_pump, row(&repaired.thermal_heat_w, device))?;
        row_mut(&mut repaired.thermal_heat_w, device).copy_from_slice(&clipped);
    }
    let tariff = &problem.feed_in_tariff_per_wh;
    for battery in 0..problem.batteries.len() {
        let [grid_levels, discharge_levels, export_levels] =
            allowed_levels(problem, settings, battery)?;
        let grid = snap(row(&repaired.battery_grid_charge, battery), &grid_levels)?;
        let mut discharge = snap(
            row(&repaired.battery_discharge_limit, battery),
            &discharge_levels,
        )?;
        let mut export = snap(row(&repaired.battery_export, battery), &export_levels)?;
        for (value, &tariff) in export.iter_mut().zip(tariff) {
            if not_positive(tariff) {
                *value = 0.0;
            }
        }
        let mut pv: Vec<f64> = row(&repaired.battery_pv_charge, battery)
            .iter()
            .map(|&pv| if pv > 0.5 { 1.0 } else { 0.0 })
            .collect();
        let limitable = pv_limit_possible(problem, settings, battery)?;
        if limitable {
            // A missing value leaves the battery free where it discharges, as without a
            // limit.
            let ceiling = row(&repaired.battery_pv_charge, battery);
            for slot in 0..pv.len() {
                pv[slot] = if ceiling[slot].is_nan() {
                    if discharge[slot] > 0.0 { 1.0 } else { pv[slot] }
                } else {
                    np::clip(ceiling[slot], 0.0, 1.0)
                };
            }
        }
        if !settings.pv_switchable_of(battery) {
            for slot in 0..pv.len() {
                if !(pv[slot] > 0.0 || (limitable && discharge[slot] > 0.0)) {
                    pv[slot] = 1.0;
                }
            }
        }
        let charging: Vec<bool> = grid.iter().map(|&grid| grid > 0.0).collect();
        for slot in 0..grid.len() {
            if export[slot] > 0.0 {
                discharge[slot] = 1.0;
            }
            if !limitable && discharge[slot] > 0.0 {
                pv[slot] = 1.0;
            }
            if export[slot] > 0.0 {
                pv[slot] = 0.0;
            }
        }
        let zeros = vec![0.0; grid.len()];
        let ones = vec![1.0; grid.len()];
        row_mut(&mut repaired.battery_grid_charge, battery).copy_from_slice(&grid);
        put_where(
            row_mut(&mut repaired.battery_discharge_limit, battery),
            &charging,
            &zeros,
            &discharge,
        );
        put_where(
            row_mut(&mut repaired.battery_export, battery),
            &charging,
            &zeros,
            &export,
        );
        put_where(
            row_mut(&mut repaired.battery_pv_charge, battery),
            &charging,
            &ones,
            &pv,
        );
        let hold = held_slots(problem, battery)?;
        if hold > 0 {
            let action = held_action(problem, battery)?;
            row_mut(&mut repaired.battery_grid_charge, battery)[..hold].fill(action[0]);
            row_mut(&mut repaired.battery_discharge_limit, battery)[..hold].fill(action[1]);
            row_mut(&mut repaired.battery_pv_charge, battery)[..hold].fill(action[2]);
            row_mut(&mut repaired.battery_export, battery)[..hold].fill(action[3]);
        }
    }
    let available = &problem.kernel_arrays()?.storage_available;
    let batteries = problem.batteries.len();
    for (vehicle, unit) in problem.vehicles.iter().enumerate() {
        let mut levels = vec![0.0];
        levels.extend(planned_levels(problem, unit)?);
        let charge = snap(row(&repaired.vehicle_charge, vehicle), &levels)?;
        let target = row_mut(&mut repaired.vehicle_charge, vehicle);
        for slot in 0..target.len() {
            target[slot] = if available[[batteries + vehicle, slot]] > 0.0 {
                charge[slot]
            } else {
                0.0
            };
        }
    }
    if !problem.vehicles.is_empty() {
        let result = simulate(problem, &repaired, 0, None, None, None)?;
        for (vehicle, unit) in problem.vehicles.iter().enumerate() {
            let full_wh = unit.max_soc_pct / 100.0 * unit.capacity_wh;
            let target = row_mut(&mut repaired.vehicle_charge, vehicle);
            for (slot, value) in target.iter_mut().enumerate() {
                if result.soc_wh[[batteries + vehicle, slot]] >= full_wh - 1e-6 {
                    *value = 0.0;
                }
            }
        }
    }
    for (index, schedule) in space.appliances.iter().enumerate() {
        let cycles = *tuple_item(&problem.appliance_cycles, index)?;
        let (_, windows) = schedule.runnable(cycles)?; // one window per cycle that runs
        starts_of(&repaired, index)?;
        let mut previous: Option<i64> = None;
        let width = repaired.appliance_starts.shape()[1];
        for cycle in 0..cycles {
            if cycle >= width {
                return Err(Error::numpy_index(signed(cycle), 1, width));
            }
            let Some(window) = windows.get(cycle) else {
                repaired.appliance_starts[[index, cycle]] = -1;
                continue;
            };
            let options: Vec<i64> = window
                .iter()
                .copied()
                .filter(|&slot| {
                    previous.is_none_or(|previous| schedule.starts_after(slot, previous))
                })
                .collect();
            let mut wanted = repaired.appliance_starts[[index, cycle]];
            if wanted < 0 {
                wanted = *options.first().ok_or_else(|| Error::numpy_index(0, 0, 0))?;
            }
            // np.argmin of the int64 distances: the first least one. numpy's int64
            // arithmetic wraps.
            let mut best = 0;
            let mut least = None;
            for (position, &slot) in options.iter().enumerate() {
                let distance = slot.wrapping_sub(wanted).wrapping_abs();
                if least.is_none_or(|least| distance < least) {
                    least = Some(distance);
                    best = position;
                }
            }
            let pick = *options
                .get(best)
                .ok_or_else(|| Error::value("attempt to get argmin of an empty sequence"))?;
            repaired.appliance_starts[[index, cycle]] = pick;
            previous = Some(pick);
        }
        for cycle in cycles..width {
            repaired.appliance_starts[[index, cycle]] = -1;
        }
    }
    Ok(normalize_discharge(problem, &repaired, settings, None)?.unwrap_or(repaired))
}
