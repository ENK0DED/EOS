//! Native planner size checks. Compute dimensions without reading providers,
//! measurements or profiles, and never allocate by a requested dimension.
use crate::grid::{GridSizes, TimeGrid, measure_grid};
use crate::live::section;
use crate::request::RuntimeForecasts;
use crate::{Error, Result};
use eos_config::config::ConfigEos;
use eos_devsettings::common::{field, instance, int_of};
use eos_devsettings::homeappliancesettings::try_effective_num_cycles;
use eos_pydantic::value::{ModelInstance, Value};
use eos_time::datetime::DateTime;

/// Estimated dimensions before checking forecast coverage or scheduling devices.
#[derive(Debug, Default)]
pub struct Workload {
    /// Number of planned control intervals.
    pub control_slots: Option<i64>,
    /// Tail limited by the prediction budget. Gaps can shorten it further.
    pub tail_slots: Option<i64>,
    /// Slots per live series, including the prefix from local midnight.
    pub forecast_slots: Option<i64>,
    /// Sum of effective cycles times control slots over configured appliances.
    pub cycle_slots: Option<i64>,
    /// Advisory estimates, independent of the planner's safety limits.
    pub warnings: Vec<String>,
    /// Unsatisfied hard bounds, in validation order.
    pub errors: Vec<String>,
}

impl Workload {
    /// Estimate a run using the EMS slot start and the unrounded observation.
    ///
    /// # Errors
    /// Malformed settings or an unrepresentable grid.
    pub fn estimate(
        config: &ConfigEos,
        sizes: &GridSizes,
        start: &DateTime,
        observation: &DateTime,
        supplied: &RuntimeForecasts,
    ) -> Result<Self> {
        let grid = measure_grid(sizes, start, observation)?;
        let mut work = Self {
            control_slots: Some(grid.control_slots),
            tail_slots: Some(grid.requested_tail_slots),
            forecast_slots: grid.forecast_slots(),
            cycle_slots: Some(0),
            ..Self::default()
        };
        if let Err(e) = grid.check_size() {
            work.errors.push(e.message);
            work.cycle_slots = None;
            return Ok(work);
        }
        let live = supplied.pv_forecast_wh.is_none()
            || supplied.total_load.is_none()
            || supplied.electricity_price_per_wh.is_none()
            || supplied.feed_in_tariff_per_wh.is_none();
        if live {
            if let Err(e) = grid.check_live_forecast() {
                work.errors.push(e.message);
            }
            if grid.prediction_hours < sizes.horizon_hours {
                work.errors.push(format!(
                    "prediction.hours={} must be at least optimization.horizon_hours={} for live forecasts.",
                    grid.prediction_hours, sizes.horizon_hours
                ));
            }
        }
        let devices = section(config, "devices")?;
        // Every configured appliance participates, just as in Devices::from_settings.
        if let Value::Dict(items) = field(devices, "home_appliances") {
            for (key, value) in items.iter() {
                let model =
                    instance(value).ok_or_else(|| Error::value("Invalid home appliance."))?;
                let count = try_effective_num_cycles(model).map_err(|e| Error::value(e.message))?;
                let cycles = int_of(&count);
                work.cycle_slots = work
                    .cycle_slots
                    .and_then(|total| total.checked_add(cycles?.checked_mul(grid.control_slots)?));
                if let Err(e) = check_cycles(&key.str(), cycles, &grid, || count.str()) {
                    work.errors.push(e.message);
                }
                if let Err(e) = crate::appliances::check_profile(model) {
                    work.errors.push(e.message);
                }
            }
        }
        if work.errors.is_empty() {
            work.cost_warnings(&grid, live);
            work.thermal_warnings(config, devices, &grid);
        }
        Ok(work)
    }

    // Estimate only the size-dependent omissions. Reading the heat pump
    // performance maps and measurement history belongs to thermal resolution.
    fn thermal_warnings(&mut self, config: &ConfigEos, devices: &ModelInstance, grid: &TimeGrid) {
        let Value::Dict(sources) = field(devices, "heat_sources") else {
            return;
        };
        let Ok(thermal) = section(config, "thermal") else {
            return;
        };
        let Value::Dict(zones) = field(thermal, "zones") else {
            return;
        };
        let presence = section(config, "presence").is_ok_and(|settings| {
            field(settings, "provider").as_str_like() == Some("PresenceHistory")
        });
        for (id, value) in sources.iter() {
            let Some(source) = instance(value) else {
                continue;
            };
            if !matches!(field(source, "enabled"), Value::Bool(true))
                || field(source, "kind").as_str_like() != Some("heat_pump")
            {
                continue;
            }
            let Value::List(ids) = field(source, "zone_ids") else {
                continue;
            };
            let [key] = ids.as_slice() else { continue };
            let Some(zone) = zones.get(key).and_then(instance) else {
                continue;
            };
            if !matches!(field(zone, "enabled"), Value::Bool(true)) {
                continue;
            }
            let uses_presence = presence && field(zone, "presence_area_id").as_str_like().is_some();
            if let Err(e) = crate::thermal::check_horizon(grid, uses_presence) {
                self.warnings
                    .push(format!("Heat source {} will be omitted. {e}", id.str()));
            }
        }
    }

    fn cost_warnings(&mut self, grid: &TimeGrid, live: bool) {
        let control = grid.control_slots;
        let tail = grid.requested_tail_slots;
        if control > 288 || control + tail > 672 {
            self.warnings.push(format!(
                "Planning {control} control slots and {tail} tail slots may be slow. Shorten optimization.horizon_hours or optimization.tail_horizon_hours."
            ));
        }
        if live && let Some(n) = self.forecast_slots.filter(|n| *n > 1000) {
            self.warnings.push(format!(
                "Each live forecast needs {n} slots. Reduce prediction.hours to limit memory use."
            ));
        }
        if let Some(n) = self.cycle_slots.filter(|n| *n >= 10_000) {
            self.warnings.push(format!(
                "Home appliances require {n} cycle-slot combinations. Reduce num_cycles or shorten optimization.horizon_hours to speed up scheduling."
            ));
        }
    }
}

pub(crate) fn check_cycles(
    id: &str,
    cycles: Option<i64>,
    grid: &TimeGrid,
    actual: impl FnOnce() -> String,
) -> Result<()> {
    let Some(cycles) = cycles.filter(|n| (1..=4096).contains(n)) else {
        return Err(Error::value(format!(
            "devices.home_appliances.{id} has {} effective cycles. Set num_cycles or cycle_time_windows to give 1 to 4096 cycles.",
            actual()
        )));
    };
    let slots = grid.control_slots;
    let work = cycles.saturating_mul(slots);
    if work > 1_000_000 {
        return Err(Error::value(format!(
            "devices.home_appliances.{id} requires {cycles} effective cycles × {slots} control slots = {work} cycle-slot combinations. The maximum per appliance is 1000000. Reduce num_cycles, cycle_time_windows or optimization.horizon_hours."
        )));
    }
    Ok(())
}
