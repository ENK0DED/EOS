//! The planning request: configuration, resolved devices and forecasts become a planning
//! task. Port of `optimization/request/request.py`.
//!
//! `PlanningRequest.resolve` reads the configuration, the measurements and the forecast
//! providers through singletons. Here the parts it reads come in as plain inputs:
//! [`RequestSettings`] holds the configuration fields, [`ElectricDevices`] the resolved
//! devices, the thermal devices come from the thermal resolver and the forecasts from
//! [`crate::grid::read_series`] and [`crate::grid::slice_forecasts`]. [`planning_task`] is
//! the end of `resolve`: it builds the problem, the search and objective settings and the
//! search space (`_problem`, `_search`, `_objective`).
//

use eos_appliance::appliancescheduling::estimate_daily_load;
use eos_kernel::problem::{GridConnection, PlanningProblem, PlanningProblemArgs};
use eos_numeric::py;
use eos_objective::objective::{
    ObjectiveSettings, TerminalValueSettings, ThermalObjectiveSettings,
};
use eos_objective::terminalvalue::trailing_window;
use eos_pydantic::value::Int;
use eos_search::actions::export_possible;
use eos_search::settings::{ApplianceSchedule, SearchSettings, SearchSpace};

use crate::error::{Error, Result};
use crate::grid::{Forecasts, TimeGrid};
use crate::requestdevices::{BatterySearchSettings, ElectricDevices};
use crate::task::{ApplianceInput, PlanningTask, PlanningWarning, ThermalDeviceInfo};

/// `optimization/searchsettings.py:SearchEffort`: how much work the search puts into one
/// planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchEffort {
    /// `LOW`: coarse state grid and few passes.
    Low,
    /// `NORMAL`: the measured default.
    #[default]
    Normal,
    /// `HIGH`: finer state grid and more passes.
    High,
}

impl SearchEffort {
    /// `EFFORT_DP_TRANSITIONS[effort]`: transitions per single device planning.
    #[must_use]
    pub fn dp_transitions(self) -> i64 {
        match self {
            Self::Low => 10_000,
            Self::Normal => 30_000,
            Self::High => 100_000,
        }
    }

    /// `EFFORT_MAX_PASSES[effort]`: passes over the devices.
    #[must_use]
    pub fn max_passes(self) -> i64 {
        match self {
            Self::Low => 4,
            Self::Normal => 8,
            Self::High => 12,
        }
    }
}

/// A value of `optimization.penalties` (`dict[str, Union[float, int, str]]`), as pydantic
/// validated it.
#[derive(Debug, Clone, PartialEq)]
pub enum PenaltyValue {
    /// A float.
    Float(f64),
    /// An int.
    Int(Int),
    /// A text.
    Str(String),
}

impl PenaltyValue {
    /// `float(value)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for a text that is no number, `OverflowError` for an int beyond the
    /// floats.
    pub fn float(&self) -> Result<f64> {
        match self {
            Self::Float(value) => Ok(*value),
            Self::Int(value) => value
                .to_f64()
                .ok_or_else(|| Error::new("OverflowError", "int too large to convert to float")),
            Self::Str(text) => Ok(eos_time::pystr::float(text)?),
        }
    }
}

/// The fields of the configuration `PlanningRequest.resolve` reads after the time grid.
///
/// `config.optimization` (`OptimizationCommonSettings`), `config.devices.grid_connection`
/// (`GridConnectionSettings`) and `config.feedintariff.direct_marketing_enabled`, as
/// the validated settings hold them.
#[derive(Debug, Clone, PartialEq)]
pub struct RequestSettings {
    /// Failure of configuration migration that prevents this run.
    pub planning_block: Option<String>,
    /// `optimization.terminal_value_mode`: `AUTO` or `FIXED`.
    pub terminal_value_mode: String,
    /// `optimization.terminal_value_euro_per_kwh`.
    pub terminal_value_euro_per_kwh: f64,
    /// `optimization.terminal_value_window_hours` (at least 1).
    pub terminal_value_window_hours: i64,
    /// `optimization.penalties`, in the order of the dict.
    pub penalties: Vec<(String, PenaltyValue)>,
    /// `optimization.search.effort`.
    pub effort: SearchEffort,
    /// `optimization.search.time_budget_seconds`.
    pub time_budget_seconds: Option<f64>,
    /// `devices.grid_connection.import_limit_w`.
    pub import_limit_w: Option<f64>,
    /// `devices.grid_connection.export_limit_w`.
    pub export_limit_w: Option<f64>,
    /// `devices.grid_connection.import_limit_penalty_eur_per_kwh`.
    pub import_limit_penalty_eur_per_kwh: f64,
    /// `feedintariff.direct_marketing_enabled`.
    pub direct_marketing_enabled: bool,
    /// Whether a feed-in tariff provider is configured (`feedintariff.provider` is not
    /// `None`). Without one the planning takes a feed-in tariff of 0 where the prediction
    /// holds no value.
    pub feed_in_tariff_provider: bool,
}

impl Default for RequestSettings {
    /// The defaults of the settings models.
    fn default() -> Self {
        Self {
            planning_block: None,
            terminal_value_mode: "AUTO".to_owned(),
            terminal_value_euro_per_kwh: 0.0,
            terminal_value_window_hours: 24,
            penalties: vec![
                (
                    "ev_soc_miss".to_owned(),
                    PenaltyValue::Int(Int::from(10_i64)),
                ),
                ("ac_charge_break_even".to_owned(), PenaltyValue::Float(1.0)),
                (
                    "battery_full_charge_miss".to_owned(),
                    PenaltyValue::Int(Int::from(10_i64)),
                ),
                (
                    "battery_reserve_miss".to_owned(),
                    PenaltyValue::Int(Int::from(10_i64)),
                ),
            ],
            effort: SearchEffort::Normal,
            time_budget_seconds: None,
            import_limit_w: None,
            export_limit_w: None,
            import_limit_penalty_eur_per_kwh: 10.0,
            direct_marketing_enabled: false,
            feed_in_tariff_provider: false,
        }
    }
}

impl RequestSettings {
    /// `float(penalties.get(key, default))`.
    fn penalty(&self, key: &str, default: f64) -> Result<f64> {
        self.penalties
            .iter()
            .find(|(name, _)| name == key)
            .map_or(Ok(default), |(_, value)| value.float())
    }
}

/// `values[start:end]` of a series.
fn slice(values: &[f64], start: usize, end: usize) -> Vec<f64> {
    let end = end.min(values.len());
    values.get(start.min(end)..end).unwrap_or_default().to_vec()
}

/// `PlanningRequest._problem`: the planning problem; slot 0 of PV and load is reduced to
/// the part ahead.
///
/// # Errors
///
/// The validation errors of the problem (`ValueError`), `IndexError` for forecasts without
/// a slot when slot 0 has begun.
pub fn problem_of(
    grid: &TimeGrid,
    devices: &ElectricDevices<'_>,
    forecasts: &Forecasts,
    thermal: &[ThermalDeviceInfo],
    settings: &RequestSettings,
) -> Result<PlanningProblem> {
    let control = forecasts.control_slots;
    let fraction = grid.first_slot_fraction()?;
    let mut pv = slice(&forecasts.pv_wh, 0, control);
    let mut load = slice(&forecasts.load_wh, 0, control);
    if fraction < 1.0 {
        for series in [&mut pv, &mut load] {
            let first = series.first_mut().ok_or_else(|| {
                Error::new(
                    "IndexError",
                    "index 0 is out of bounds for axis 0 with size 0",
                )
            })?;
            *first *= fraction;
        }
    }
    // A reserve as a margin on the load forecast (reserve_mode "load_margin"); its slot 0
    // is already the part ahead.
    let margin = devices.load_margin_wh.clone();
    if !margin.is_empty() {
        load = match (load.len(), margin.len()) {
            (held, added) if held == added => {
                load.iter().zip(&margin).map(|(a, b)| a + b).collect()
            }
            (_, 1) => load.iter().map(|a| a + margin[0]).collect(),
            (1, _) => margin.iter().map(|b| load[0] + b).collect(),
            (held, added) => {
                return Err(Error::value(format!(
                    "operands could not be broadcast together with shapes ({held},) ({added},) "
                )));
            }
        };
    }
    let rest = usize::MAX;
    let args = PlanningProblemArgs {
        batteries: devices.batteries.clone(),
        vehicles: devices.vehicles.clone(),
        inverters: devices.inverters.clone(),
        appliances: devices.appliances.clone(),
        appliance_cycles: devices
            .appliance_inputs
            .iter()
            .map(|item| item.runs.len().max(1))
            .collect(),
        thermal: thermal.iter().map(|info| info.params.clone()).collect(),
        grid: GridConnection {
            import_limit_w: settings.import_limit_w,
            export_limit_w: settings.export_limit_w,
        },
        first_slot_fraction: fraction,
        direct_marketing: settings.direct_marketing_enabled,
        tail_pv_wh: slice(&forecasts.pv_wh, control, rest),
        tail_load_wh: slice(&forecasts.load_wh, control, rest),
        tail_import_price_per_wh: slice(&forecasts.price_per_wh, control, rest),
        tail_feed_in_tariff_per_wh: slice(&forecasts.tariff_per_wh, control, rest),
        load_margin_wh: margin,
        ..PlanningProblemArgs::new(
            grid.slot_duration_h(),
            pv,
            load,
            slice(&forecasts.price_per_wh, 0, control),
            slice(&forecasts.tariff_per_wh, 0, control),
        )
    };
    Ok(PlanningProblem::new(args)?)
}

/// `sorted(levels)` of validated levels (finite, so the order of `<` is total).
fn sorted(levels: &[f64]) -> Vec<f64> {
    let mut levels = levels.to_vec();
    levels.sort_by(f64::total_cmp);
    levels
}

/// `PlanningRequest._search`: the search settings from the device settings and the
/// search block.
///
/// # Errors
///
/// The `ValueError` of `SearchSettings.__post_init__` for invalid levels or a budget.
pub fn search_of(
    battery_settings: &[BatterySearchSettings],
    settings: &RequestSettings,
) -> Result<SearchSettings> {
    let discharge = battery_settings
        .iter()
        .map(|device| match &device.discharge_rates {
            Some(rates) if device.adapter_supports_discharge_limit && !rates.is_empty() => {
                sorted(rates)
            }
            _ => vec![1.0],
        })
        .collect();
    let export = battery_settings
        .iter()
        .map(|device| match &device.grid_export_rates {
            Some(rates) => sorted(rates),
            None => vec![1.0],
        })
        .collect();
    let search = SearchSettings {
        battery_discharge_levels: discharge,
        battery_export_levels: export,
        battery_pv_switchable: battery_settings
            .iter()
            .map(|device| device.pv_charge_switchable)
            .collect(),
        battery_pv_limitable: battery_settings
            .iter()
            .map(|device| device.adapter_supports_pv_charge_limit)
            .collect(),
        dp_transitions: settings.effort.dp_transitions(),
        max_passes: settings.effort.max_passes(),
        time_budget_s: settings.time_budget_seconds,
        ..SearchSettings::default()
    };
    Ok(search.checked()?)
}

/// `set.intersection(*levels)` sorted descending; empty without batteries.
fn shared_levels(levels: &[Vec<f64>]) -> Vec<f64> {
    let Some((first, others)) = levels.split_first() else {
        return Vec::new();
    };
    let mut shared: Vec<f64> = Vec::new();
    for &level in first {
        if !shared.contains(&level) && others.iter().all(|other| other.contains(&level)) {
            shared.push(level);
        }
    }
    shared.sort_by(|a, b| b.total_cmp(a));
    shared
}

/// `PlanningRequest._objective`: the objective settings (terminal value, targets and
/// penalty prices).
///
/// # Errors
///
/// `ValueError` (and `OverflowError`) of a penalty that is no number, the errors of
/// `estimate_daily_load`, `IndexError` for a problem with batteries the search settings do
/// not know.
pub fn objective_of(
    grid: &TimeGrid,
    devices: &ElectricDevices<'_>,
    forecasts: &Forecasts,
    thermal: &[ThermalDeviceInfo],
    problem: &PlanningProblem,
    search: &SearchSettings,
    settings: &RequestSettings,
) -> Result<ObjectiveSettings> {
    let auto = settings.terminal_value_mode == "AUTO";
    let window_slots = settings
        .terminal_value_window_hours
        .checked_mul(grid.slots_per_hour())
        .ok_or_else(|| Error::undefined("a terminal value window beyond 64 bits"))?;
    let window_slots = py::max(window_slots, 1);
    let mut window_estimate = None;
    let mut tail_estimate = None;
    if auto && !devices.batteries.is_empty() {
        // Daily appliances keep running after the horizon: their expected load is part of
        // the demand the tail and the continuation curve evaluate.
        let control = i64::try_from(forecasts.control_slots)
            .map_err(|_| Error::undefined("a horizon beyond 64 bits"))?;
        let end_slot = control + forecasts.tail_slots();
        let base = trailing_window(Some(&forecasts.load_wh), end_slot, window_slots);
        let inputs: &[ApplianceInput<'_>] = &devices.appliance_inputs;
        let base_len =
            i64::try_from(base.len()).map_err(|_| Error::undefined("a window beyond 64 bits"))?;
        window_estimate = Some(estimate_daily_load(
            inputs,
            &grid.start,
            end_slot - base_len,
            end_slot,
            false,
        )?);
        if grid.requested_tail_slots > 0 {
            tail_estimate = Some(estimate_daily_load(
                inputs,
                &grid.start,
                control,
                end_slot,
                true,
            )?);
        }
    }
    // The tail pools stored energy. Only shared levels can be used without assuming that
    // energy stored in a battery may be sold at a level forbidden for that battery.
    let mut export_levels = Vec::with_capacity(problem.batteries.len());
    let mut pv_switchable = true;
    for index in 0..problem.batteries.len() {
        export_levels.push(if export_possible(problem, index)? {
            search.export_levels_of(index)
        } else {
            Vec::new()
        });
        pv_switchable &= search.pv_switchable_of(index);
    }
    // Local discharge of the pool: each battery at its own highest ceiling.
    let powers: Vec<f64> = problem
        .batteries
        .iter()
        .map(|unit| unit.max_discharge_power_w)
        .collect();
    let discharge_w = py::sum(&powers);
    let ceilings: Vec<f64> = powers
        .iter()
        .enumerate()
        .map(|(index, &power)| {
            // `max(levels, default=0.0)`.
            let levels = search.discharge_levels_of(index);
            let highest = levels.split_first().map_or(0.0, |(&first, rest)| {
                rest.iter().copied().fold(first, py::max)
            });
            power * highest
        })
        .collect();
    let ceiling_w = py::sum(&ceilings);
    let terminal = TerminalValueSettings {
        mode: if auto { "AUTO" } else { "FIXED" }.to_owned(),
        fixed_price_per_wh: settings.terminal_value_euro_per_kwh / 1000.0,
        lookahead: grid.requested_tail_slots > 0,
        window_slots,
        tail_charge_rates: devices.charge_rates.clone(),
        tail_discharge_limit: if discharge_w > 0.0 {
            ceiling_w / discharge_w
        } else {
            1.0
        },
        tail_export_rates: shared_levels(&export_levels),
        tail_pv_charge_switchable: pv_switchable,
        appliance_estimate_window_wh: window_estimate,
        appliance_estimate_tail_wh: tail_estimate,
    };
    let mut thermal_prices = ThermalObjectiveSettings::default();
    if let Some((first, rest)) = thermal.split_first() {
        let (comfort, protection) = rest.iter().fold(
            (first.comfort_eur_per_kh, first.protection_eur_per_kh),
            |(comfort, protection), info| {
                (
                    py::max(comfort, info.comfort_eur_per_kh),
                    py::max(protection, info.protection_eur_per_kh),
                )
            },
        );
        thermal_prices = ThermalObjectiveSettings {
            comfort_eur_per_kh: comfort,
            protection_eur_per_kh: protection,
            ..ThermalObjectiveSettings::default()
        };
    }
    Ok(ObjectiveSettings {
        terminal_value: terminal,
        vehicle_targets: devices.vehicle_targets.clone(),
        full_charge_targets: devices.full_charge_targets.clone(),
        reserve_targets: devices.reserve_targets.clone(),
        vehicle_miss_eur_per_pct: settings.penalty("ev_soc_miss", 10.0)?,
        full_charge_miss_eur_per_pct: settings.penalty("battery_full_charge_miss", 10.0)?,
        reserve_miss_eur_per_pct_h: settings.penalty("battery_reserve_miss", 10.0)?,
        ac_break_even_factor: settings.penalty("ac_charge_break_even", 1.0)?,
        import_limit_eur_per_kwh: settings.import_limit_penalty_eur_per_kwh,
        thermal: thermal_prices,
    })
}

/// A Python int of the appliance layer as a slot or gap.
fn slots(value: &eos_appliance::pynum::Int) -> Result<i64> {
    value
        .to_i64()
        .ok_or_else(|| Error::undefined(format!("a slot count beyond 64 bits: {value}")))
}

/// The `SearchSpace` of `PlanningRequest.resolve`: the start slots of each run of every
/// appliance, one empty list for an appliance without runs.
///
/// # Errors
///
/// `Undefined` for a gap beyond 64 bits.
pub fn space_of(inputs: &[ApplianceInput<'_>]) -> Result<SearchSpace> {
    let mut appliances = Vec::with_capacity(inputs.len());
    for item in inputs {
        let mut allowed: Vec<Vec<i64>> = item
            .runs
            .iter()
            .map(|run| run.allowed_starts.clone())
            .collect();
        if allowed.is_empty() {
            allowed.push(Vec::new());
        }
        appliances.push(ApplianceSchedule {
            allowed_starts: allowed,
            min_gap_slots: slots(&item.separation.slots)?,
            first_gap_slots: Some(slots(&item.separation.after_now)?),
        });
    }
    Ok(SearchSpace { appliances })
}

/// The end of `PlanningRequest.resolve`: the planning task of resolved devices, thermal
/// devices and forecasts.
///
/// `forecast_warnings` are those of [`forecasts`], `thermal_warnings` those of
/// `ThermalResolver.resolve_available`: the warnings of the devices stand between them.
///
/// # Errors
///
/// Those of [`problem_of`], [`search_of`], [`objective_of`] and [`space_of`].
pub fn planning_task<'a>(
    grid: TimeGrid,
    forecasts: Forecasts,
    devices: ElectricDevices<'a>,
    thermal: Vec<ThermalDeviceInfo>,
    forecast_warnings: Vec<PlanningWarning>,
    thermal_warnings: Vec<PlanningWarning>,
    settings: &RequestSettings,
) -> Result<PlanningTask<'a>> {
    settings.check_block()?;
    let problem = problem_of(&grid, &devices, &forecasts, &thermal, settings)?;
    let search = search_of(&devices.battery_settings, settings)?;
    let objective = objective_of(
        &grid, &devices, &forecasts, &thermal, &problem, &search, settings,
    )?;
    let space = space_of(&devices.appliance_inputs)?;
    let appliance_pinned_end_slots = devices
        .appliance_inputs
        .iter()
        .map(|item| slots(&item.model.pinned_end_slot))
        .collect::<Result<Vec<_>>>()?;
    let mut warnings = forecast_warnings;
    warnings.extend(devices.warnings);
    warnings.extend(thermal_warnings);
    Ok(PlanningTask {
        problem,
        objective,
        search,
        space,
        grid,
        forecasts,
        battery_ids: devices.battery_ids,
        vehicle_ids: devices.vehicle_ids,
        inverter_ids: devices.inverter_ids,
        appliance_ids: devices.appliance_ids,
        appliance_pinned_end_slots,
        thermal,
        appliance_inputs: devices.appliance_inputs,
        warnings,
    })
}

impl RequestSettings {
    /// Refuse planning after a failed migration, before updating any providers.
    ///
    /// # Errors
    /// The reason returned by `config.planning_block()`.
    pub fn check_block(&self) -> Result<()> {
        match &self.planning_block {
            None => Ok(()),
            Some(reason) => Err(Error::value(reason)),
        }
    }
}

/// `RuntimeForecasts`: overrides are already Wh per slot and EUR per Wh, from local midnight.
#[derive(Default, Debug, Clone)]
pub struct RuntimeForecasts {
    /// PV production in Wh.
    pub pv_forecast_wh: Option<Vec<f64>>,
    /// Consumption in Wh.
    pub total_load: Option<Vec<f64>>,
    /// Import price in EUR per Wh.
    pub electricity_price_per_wh: Option<Vec<f64>>,
    /// Export price in EUR per Wh.
    pub feed_in_tariff_per_wh: Option<Vec<f64>>,
}

/// The module of the reference that logs the messages of this file.
const MODULE: &str = "optimization.request.request";

/// The message of the planning without a feed-in tariff provider (`_without_remuneration`).
pub const NO_FEED_IN_PROVIDER: &str = "No feed-in tariff provider is configured \
    (feedintariff.provider): planning with a feed-in tariff of 0. Set a provider to plan \
    with a remuneration.";

/// `_feed_in_default_warned`: whether the planning has warned about a missing feed-in tariff
/// provider in this process.
static FEED_IN_DEFAULT_WARNED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `_without_remuneration`: the feed-in tariff series with 0 for every missing value (NaN),
/// for a system without a feed-in tariff provider. Values that the prediction holds stay.
///
/// The first run of the process that needs the zeros logs [`NO_FEED_IN_PROVIDER`] as a
/// warning, later ones as a debug message.
pub fn without_remuneration(tariffs: &mut [f64]) {
    if !tariffs.iter().any(|value| value.is_nan()) {
        return;
    }
    if FEED_IN_DEFAULT_WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eos_log::debug!(MODULE, "{NO_FEED_IN_PROVIDER}");
    } else {
        eos_log::warning!(MODULE, "{NO_FEED_IN_PROVIDER}");
    }
    for value in tariffs.iter_mut().filter(|value| value.is_nan()) {
        *value = 0.0;
    }
}

/// The first line of `str(e)` as the reference names the cause of a failed update:
/// `str(e).splitlines()[0] if str(e) else type(e).__name__`.
fn cause_of(error: &Error) -> String {
    eos_time::pystr::splitlines(&error.message)
        .into_iter()
        .next()
        .unwrap_or_else(|| error.class.to_owned())
}

/// `PlanningRequest._forecasts`: read or take the four forecast series and cut them to the
/// grid.
///
/// The providers are updated once if a series is read, unless the energy management has
/// updated them in this run (`predictions_updated`). A failing provider does not stop the
/// planning: it plans with the data held and notes the failure (a warning
/// `prediction_update_failed` and a line of the log); series that still miss values in the
/// control horizon stop it in `slice_forecasts`. Without a feed-in tariff provider
/// (`feed_in_tariff_provider`) the feed-in tariff is 0 where the prediction holds no value.
///
/// # Errors
/// A store error or a gap in the required control horizon.
pub fn forecasts(
    grid: &TimeGrid,
    prediction: &mut dyn crate::forecast::PredictionSource,
    supplied: &RuntimeForecasts,
    predictions_updated: bool,
    feed_in_tariff_provider: bool,
) -> Result<(Forecasts, Vec<PlanningWarning>)> {
    let given = [
        &supplied.pv_forecast_wh,
        &supplied.total_load,
        &supplied.electricity_price_per_wh,
        &supplied.feed_in_tariff_per_wh,
    ];
    let mut warnings = Vec::new();
    if !predictions_updated
        && given.iter().any(|values| values.is_none())
        && let Err(error) = prediction.update_data()
    {
        let cause = cause_of(&error);
        // The reference adds the cause, which can quote the answer or the address of a
        // provider. It stays in the warning of the plan.
        eos_log::warning!(
            MODULE,
            "Prediction update failed, planning with the data held."
        );
        warnings.push(PlanningWarning::new(
            "prediction_update_failed",
            format!("The predictions could not be updated; planned with the data held. {cause}"),
            Vec::new(),
        ));
    }
    let mut read = |values: &Option<Vec<f64>>, key: &str, energy: bool| {
        crate::grid::read_series(prediction, grid, key, energy, values.as_deref())
    };
    let pv = read(&supplied.pv_forecast_wh, "pvforecast_ac_power", true)?;
    let load = read(&supplied.total_load, "loadforecast_power_w", true)?;
    let prices = read(
        &supplied.electricity_price_per_wh,
        "elecprice_marketprice_wh",
        false,
    )?;
    let mut tariffs = read(&supplied.feed_in_tariff_per_wh, "feed_in_tariff_wh", false)?;
    if supplied.feed_in_tariff_per_wh.is_none() && !feed_in_tariff_provider {
        without_remuneration(&mut tariffs);
    }
    Ok((
        crate::grid::slice_forecasts(grid, &pv, &load, &prices, &tariffs)?,
        warnings,
    ))
}

/// Inputs of `PlanningRequest.resolve` and `run_planning` for one EMS run.
/// Application time is the caller's eos-time context, including generated IDs.
pub struct PlanningRequest<'a, 'r> {
    /// Optimization, grid and tariff settings.
    pub settings: &'r RequestSettings,
    /// Control and tail horizons.
    pub sizes: &'r crate::grid::GridSizes,
    /// First control slot.
    pub start: &'r eos_time::datetime::DateTime,
    /// Time of the run.
    pub observation: &'r eos_time::datetime::DateTime,
    /// Forecast series from midnight.
    pub supplied: &'r RuntimeForecasts,
    /// Configured devices in declaration order.
    pub devices: &'r crate::requestdevices::Devices<'a>,
    /// Runtime SoC and plug-in data.
    pub observations: &'r crate::requestdevices::Observations,
    /// Age limit for a measured SoC.
    pub max_age_seconds: i64,
    /// Measurements bound to the observation.
    pub measurements: &'r dyn crate::requestdevices::Measurements,
    /// Configured sources, blocks and presence data.
    pub thermal: crate::thermal::ThermalResolver<'r>,
    /// `predictions_updated` of `resolve`: the energy management has already updated the
    /// predictions successfully in this run; they are not updated again. Standalone
    /// callers leave it `false`, so the providers are updated.
    pub predictions_updated: bool,
}

impl<'a> PlanningRequest<'a, '_> {
    /// `PlanningRequest.resolve`, in the same order as the reference.
    ///
    /// # Errors
    /// A blocked configuration, unusable forecast or invalid device input.
    pub fn resolve(
        &self,
        prediction: &mut dyn crate::forecast::PredictionSource,
        log: &mut Vec<String>,
    ) -> Result<PlanningTask<'a>> {
        self.settings.check_block()?;
        let grid = crate::grid::build_time_grid(self.sizes, self.start, self.observation)?;
        let (series, forecast_warnings) = forecasts(
            &grid,
            prediction,
            self.supplied,
            self.predictions_updated,
            self.settings.feed_in_tariff_provider,
        )?;
        if series.tail_slots() < grid.requested_tail_slots {
            eos_log::warning!(
                "optimization.request.grid",
                "{}",
                crate::grid::tail_shortened_message(&grid, &series)
            );
        }
        let ids = self
            .thermal
            .sources
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>();
        let mut resolver = crate::requestdevices::DeviceResolver {
            grid: &grid,
            runtime: self.observations,
            measurements: self.measurements,
            max_age_seconds: self.max_age_seconds,
            prices: Some(&series.price_per_wh),
            log,
        };
        let devices = resolver.resolve(self.devices, &ids)?;
        let (thermal, warnings) = self.thermal.resolve(&grid, prediction, true)?;
        planning_task(
            grid,
            series,
            devices,
            thermal,
            forecast_warnings,
            warnings,
            self.settings,
        )
    }
}

/// EMS entry point. Returns all representations together so the caller can retain
/// the last successful outcome if a later request fails.
///
/// # Errors
/// A request or search failure.
pub fn plan_request<'a>(
    request: &PlanningRequest<'a, '_>,
    prediction: &mut dyn crate::forecast::PredictionSource,
    run: crate::planner::PlanningRun<'_>,
    log: &mut Vec<String>,
) -> Result<crate::solution::PlanningOutcome<'a>> {
    crate::planner::run_planning(request.resolve(prediction, log)?, run)
}

#[cfg(test)]
mod tests {
    use super::{NO_FEED_IN_PROVIDER, without_remuneration};

    /// The first run of the process that needs the zeros warns; later ones do not, and a
    /// series without a gap never does.
    #[test]
    fn without_remuneration_warns_once() {
        use eos_log::{Level, capture};
        let mut complete = [0.1, 0.2];
        let ((), messages) = capture(Level::Debug, || without_remuneration(&mut complete));
        assert_eq!((complete, messages.len()), ([0.1, 0.2], 0));
        let mut gaps = [0.1, f64::NAN, f64::INFINITY];
        let ((), messages) = capture(Level::Debug, || without_remuneration(&mut gaps));
        assert_eq!(gaps, [0.1, 0.0, f64::INFINITY]);
        let levels = |messages: &[eos_log::Entry]| -> Vec<(Level, String)> {
            messages
                .iter()
                .map(|entry| (entry.level, entry.message.clone()))
                .collect()
        };
        assert_eq!(
            levels(&messages),
            [(Level::Warning, NO_FEED_IN_PROVIDER.to_owned())]
        );
        let mut again = [f64::NAN];
        let ((), messages) = capture(Level::Debug, || without_remuneration(&mut again));
        assert_eq!(again, [0.0]);
        assert_eq!(
            levels(&messages),
            [(Level::Debug, NO_FEED_IN_PROVIDER.to_owned())]
        );
    }
}
