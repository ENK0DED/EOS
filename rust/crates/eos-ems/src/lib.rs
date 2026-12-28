//! Energy management lifecycle of `core/ems.py`.
//!
//! The server owns one instance and runs it on its blocking worker. Exclusive access
//! serializes scheduled and on-demand runs, including the publication callback.

use eos_cache::{cache::CacheEnergyManagementStore, coreabc::Registry};
use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_devsettings::common::{field, float_of};
use eos_devsettings::profileadapter::EosProfileStore;
use eos_optimization::appliances::ApplianceSchedule;
use eos_optimization::forecast::{PredictionSource, RawSeries};
use eos_optimization::grid::seconds_between;
use eos_optimization::live::{LiveMeasurements, Settings, integer, section};
use eos_optimization::live_thermal::{LiveThermal, ThermalSettings};
use eos_optimization::planner::{PlanningRun, WarmStart, run_planning, warm_start_of};
use eos_optimization::pyops::format_g;
use eos_optimization::request::PlanningRequest;
use eos_optimization::requestdevices::Devices;
use eos_optimization::solution::{OptimizationSolution, PlanningOutcome};
use eos_optimization::task::PlanningTask;
use eos_optimization::thermal::ThermalResolver;
pub use eos_optimization::{
    Error, Result,
    forecast::{ForecastCoverage, ForecastCoverageWindow},
    requestmodel::RunInputs,
    solution::Published,
    workload::Workload,
};
use eos_profile::profilestore::ProfileStore;
use eos_pydantic::value::Value;
pub use eos_search::search::Stop;
use eos_search::search::{Clock, PerfCounter, StepClock, StoppableClock};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::from_timestamp;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;
use std::{cell::RefCell, path::PathBuf, sync::Arc};

/// EnergyManagementMode from `core/emsettings.py`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Do nothing.
    Disabled,
    /// Acquire measurements and update forecasts.
    Prediction,
    /// Update inputs, optimize and dispatch.
    Optimization,
}
impl std::str::FromStr for Mode {
    type Err = Error;
    fn from_str(name: &str) -> Result<Self> {
        match name {
            "DISABLED" => Ok(Self::Disabled),
            "PREDICTION" => Ok(Self::Prediction),
            "OPTIMIZATION" => Ok(Self::Optimization),
            _ => Err(Error::value(format!(
                "Unknown energy management mode {name}."
            ))),
        }
    }
}

/// EnergyManagementStage, including its legacy wire spelling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// No active run.
    #[default]
    Idle,
    /// Refresh adapter measurements.
    DataAcquisition,
    /// Update providers.
    ForecastRetrieval,
    /// Resolve, plan and publish.
    Optimization,
    /// Send the new plan to adapters.
    ControlDispatch,
}
impl Stage {
    /// Value visible to clients.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::DataAcquisition => "DATA_AQUISITION",
            Self::ForecastRetrieval => "FORECAST_RETRIEVAL",
            Self::Optimization => "OPTIMIZATION",
            Self::ControlDispatch => "CONTROL_DISPATCH",
        }
    }
}

/// `DiagnosticEvent` of `core/emsdiagnostics.py`: what happened in a run, for its report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The run has started.
    RunStarted,
    /// The adapters failed before planning.
    AcquisitionFailed,
    /// The predictions are being updated.
    PredictionStarted,
    /// An enabled provider failed.
    PredictionFailed,
    /// The planning has started.
    OptimizationStarted,
    /// The planning task was built from settings, measurements and forecasts.
    TaskResolved,
    /// The planning failed.
    OptimizationFailed,
    /// The adapters failed to take the new plan.
    DispatchFailed,
}
impl Event {
    /// The text in a report.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunStarted => "Starting energy management run.",
            Self::AcquisitionFailed => "DATA_AQUISITION update failed.",
            Self::PredictionStarted => "Starting energy management prediction update.",
            Self::PredictionFailed => "FORECAST_RETRIEVAL update failed.",
            Self::OptimizationStarted => "Starting energy management optimization.",
            Self::TaskResolved => "Planning task resolved.",
            Self::OptimizationFailed => "Energy management optimization failed.",
            Self::DispatchFailed => "CONTROL_DISPATCH update failed.",
        }
    }
}

/// What a failed run leaves for its report. Only `error.message` may hold values of the
/// installation; a report names the class alone.
#[derive(Clone, Debug)]
pub struct Failure {
    /// The stage in which the run failed.
    pub stage: Stage,
    /// The events of the run in their order.
    pub events: Vec<Event>,
    /// The error the caller got.
    pub error: Error,
}

/// Class of the error of an update that a client asked for (`PredictionUpdateError`). Its
/// message names no cause, which may hold credentials.
pub const PREDICTION_UPDATE_ERROR: &str = "PredictionUpdateError";

/// Options local to a single run.
#[derive(Default)]
pub struct RunOptions {
    /// Observation time. Defaults to now in the configured time zone.
    pub start_datetime: Option<DateTime>,
    /// Defaults to the configured mode. A prediction run given here fails if a provider
    /// fails, a configured one does not.
    pub mode: Option<Mode>,
    /// Validated forecast, device and event overrides.
    pub request: RunInputs,
    /// Limit battery discharging to on/off in compatibility runs.
    pub binary_discharge: bool,
    /// Update disabled prediction providers too. Adapters are never forced: they change
    /// settings and control devices.
    pub force_enable: bool,
    /// Bypass the prediction cache.
    pub force_update: bool,
}

/// Integrations of a run. Hooks are synchronous on the EMS worker. All are optional
/// for local planning with a complete runtime request.
pub trait Services {
    /// Adapter entry point for workers that can update the live configuration.
    fn adapter_mut(
        &mut self,
        _config: &mut ConfigEos,
        stage: Stage,
        start: &DateTime,
        _observation: &DateTime,
        measurement: &mut Measurement,
        published: Option<&Published>,
    ) -> Result<()> {
        self.adapter(stage, start, measurement, published)
    }
    /// Refresh using the configuration after adapter acquisition.
    fn update_prediction_with_config(
        &mut self,
        _config: &ConfigEos,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.update_prediction(start, measurement, force_enable, force_update)
    }
    /// Read a provider series using the updated configuration.
    fn raw_series_with_config(
        &mut self,
        _config: &ConfigEos,
        key: &str,
    ) -> Result<Option<RawSeries>> {
        self.raw_series(key)
    }
    /// Update enabled providers. The unforced refresh on the first omitted series
    /// is separate from the initial best-effort refresh.
    fn update_prediction(
        &mut self,
        _start: &DateTime,
        _measurement: &mut Measurement,
        _force_enable: bool,
        _force_update: bool,
    ) -> Result<()> {
        Ok(())
    }
    /// Update the data of one provider and no other.
    fn update_provider(
        &mut self,
        _config: &ConfigEos,
        _id: &str,
        _start: &DateTime,
        _measurement: &mut Measurement,
        _force_enable: bool,
        _force_update: bool,
    ) -> Result<()> {
        Err(Error::new(
            "NotImplementedError",
            "No prediction providers.",
        ))
    }
    /// Read one raw prediction key including missing values.
    fn raw_series(&mut self, _key: &str) -> Result<Option<RawSeries>> {
        Ok(None)
    }
    /// Acquire or dispatch, with access to the last successfully published plan.
    fn adapter(
        &mut self,
        _stage: Stage,
        _start: &DateTime,
        _measurement: &mut Measurement,
        _published: Option<&Published>,
    ) -> Result<()> {
        Ok(())
    }
    /// Validate the fully resolved task before search spends the run budget.
    fn before_planning(&mut self, _task: &PlanningTask<'_>) -> Result<()> {
        Ok(())
    }
    /// Prepare a compatibility response. An error aborts publication and dispatch.
    fn before_publish(&mut self, _outcome: &PlanningOutcome<'_>) -> Result<()> {
        Ok(())
    }
    /// The new plan is installed, independently of any later delivery error.
    fn plan_committed(&mut self) {}
    /// Queue the completion event for a background sender.
    fn notify(&mut self, _url: &str, _event: &serde_json::Value) -> Result<()> {
        Ok(())
    }
    /// Tells whether the server ends this run, also from another thread. The run then fails
    /// with [`CANCELLED_ERROR`] at the next step, without a plan or a control command.
    fn stop(&self) -> Option<Stop> {
        None
    }
}
impl Services for () {}

/// Class of the error of a run that the server has ended (`asyncio.CancelledError`).
pub const CANCELLED_ERROR: &str = "CancelledError";

fn check_stop(services: &dyn Services) -> Result<()> {
    if services.stop().is_some_and(|stop| stop()) {
        return Err(Error::new(CANCELLED_ERROR, "The server is stopping."));
    }
    Ok(())
}

enum Access<'a> {
    Read(&'a ConfigEos),
    Write(&'a mut ConfigEos),
}
impl Access<'_> {
    fn config(&self) -> &ConfigEos {
        match self {
            Self::Read(c) => c,
            Self::Write(c) => c,
        }
    }
}

struct Prediction<'a, 'b> {
    config: &'a ConfigEos,
    start: &'a DateTime,
    measurement: &'a LiveMeasurements<'b>,
    services: &'a mut dyn Services,
    /// The run has updated the predictions. A failed update is tried once more.
    updated: bool,
}
impl PredictionSource for Prediction<'_, '_> {
    fn update_data(&mut self) -> Result<()> {
        if self.updated {
            return Ok(());
        }
        self.services.update_prediction_with_config(
            self.config,
            self.start,
            &mut self.measurement.store.borrow_mut(),
            false,
            false,
        )
    }
    fn key_to_raw_series(&mut self, key: &str) -> Result<Option<RawSeries>> {
        self.services.raw_series_with_config(self.config, key)
    }
}

/// Health probes must observe a new start even while the run is waiting on
/// forecasts. Only the current stage and timestamps are shared with probes.
#[derive(Clone, Default)]
pub struct RunTimes(Arc<std::sync::Mutex<Timestamps>>);

#[derive(Default)]
struct Timestamps {
    stage: Stage,
    start: Option<DateTime>,
    observation: Option<DateTime>,
    last_run: Option<DateTime>,
}

fn slot_start(observation: &DateTime, interval: i64) -> Result<DateTime> {
    if !matches!(interval, 900 | 3600) {
        return Err(Error::value(
            "Optimization slots must be 900 or 3600 seconds.",
        ));
    }
    let midnight = observation.start_of("day")?.int_timestamp()?;
    let elapsed = observation.int_timestamp()? - midnight;
    let zone = observation
        .timezone()
        .cloned()
        .map_or(TzArg::Local, TzArg::Tz);
    let slot = eos_numeric::py::floor_div_int(elapsed, interval)
        .map_err(|e| Error::value(e.to_string()))?;
    Ok(from_timestamp(Num::Int(midnight + slot * interval), &zone)?)
}

/// Now in the time zone of the location.
fn site_now(config: &ConfigEos) -> Result<DateTime> {
    let zone = eos_config::general::timezone(section(config, "general")?)
        .map_err(|e| Error::value(e.message))?;
    Ok(DateTime::now(
        &zone
            .as_str_like()
            .map_or(TzArg::Local, |s| TzArg::Name(s.into())),
    )?)
}

/// Estimate a configured optimization without reading providers or changing the EMS.
/// Pass the unrounded observation in the site's time zone.
#[must_use]
pub fn workload(config: &ConfigEos, observation: &DateTime) -> Workload {
    Settings::from_config(config)
        .and_then(|settings| {
            let start = slot_start(observation, settings.sizes.interval_seconds)?;
            Workload::estimate(
                config,
                &settings.sizes,
                &start,
                observation,
                &Default::default(),
            )
        })
        .unwrap_or_else(|e| Workload {
            errors: vec![e.message],
            ..Workload::default()
        })
}

/// Keep the shared progress probe accurate even when an adapter panics.
struct ActiveRun(RunTimes);

impl Drop for ActiveRun {
    fn drop(&mut self) {
        self.0.set_stage(Stage::Idle);
    }
}

impl RunTimes {
    /// Current EMS stage, available while the worker is busy.
    pub fn stage(&self) -> Stage {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stage
    }

    fn set_stage(&self, stage: Stage) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stage = stage;
    }

    /// Initialize the first slot on demand, including when health is read first.
    ///
    /// # Errors
    /// Invalid clock or configured slot duration.
    pub fn first_slot(&self, interval: i64) -> Result<(DateTime, DateTime)> {
        let mut times = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let (Some(start), Some(observation)) = (&times.start, &times.observation) {
            return Ok((start.clone(), observation.clone()));
        }
        let observation = DateTime::now(&TzArg::Local)?;
        let start = slot_start(&observation, interval)?;
        times.start = Some(start.clone());
        times.observation = Some(observation.clone());
        Ok((start, observation))
    }

    /// Start of the current slot and completion of the last successful run.
    pub fn snapshot(&self) -> (Option<DateTime>, Option<DateTime>) {
        let times = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (times.start.clone(), times.last_run.clone())
    }
}

/// EnergyManagement. Failed runs leave the previous result, timestamp and warm start intact.
#[derive(Default)]
pub struct EnergyManagement {
    times: RunTimes,
    start: Option<DateTime>,
    observation: Option<DateTime>,
    last_run: Option<DateTime>,
    published: Option<Published>,
    previous: Option<WarmStart>,
    notify_failing: bool,
    events: Vec<Event>,
    failure: Option<Failure>,
    /// Services and the EMS share a cache registry.
    pub cache: Arc<Registry>,
    /// Shared with presence prediction and the runtime absence service.
    pub presence: Arc<std::sync::Mutex<eos_thermal::presencehistory::PresenceHistory>>,
    /// Root containing the packaged data/profile directory.
    pub package_root: PathBuf,
    /// Freeze the search stopwatch for deterministic offline replays.
    pub frozen_search: bool,
    /// Diagnostics of the most recent attempt.
    pub log: Vec<String>,
}

impl EnergyManagement {
    /// Share the health timestamps without sharing the planner.
    pub fn run_times(&self) -> RunTimes {
        self.times.clone()
    }

    /// What the latest run left if it failed.
    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    /// What the latest run left if it failed, once.
    pub fn take_failure(&mut self) -> Option<Failure> {
        self.failure.take()
    }

    /// Current management phase.
    pub fn stage(&self) -> Stage {
        self.times.stage()
    }
    /// Latest slot start, if initialized.
    pub fn start_datetime(&self) -> Option<&DateTime> {
        self.start.as_ref()
    }
    /// Resolve the lazy start property before the first run, as prediction imports do.
    ///
    /// # Errors
    /// Invalid clock or configured slot duration.
    pub fn ensure_start_datetime(&mut self, config: &ConfigEos) -> Result<DateTime> {
        if let Some(start) = &self.start {
            return Ok(start.clone());
        }
        let (start, observation) = self
            .times
            .first_slot(integer(section(config, "optimization")?, "interval_sec")?)?;
        self.start = Some(start.clone());
        self.observation = Some(observation);
        Ok(start)
    }
    /// Unrounded observation timestamp.
    pub fn observation_datetime(&self) -> Option<&DateTime> {
        self.observation.as_ref()
    }
    /// Completion time of the latest successful optimization.
    pub fn last_run_datetime(&self) -> Option<&DateTime> {
        self.last_run.as_ref()
    }
    /// Latest successful planning result.
    pub fn planning_outcome(&self) -> Option<&Published> {
        self.published.as_ref()
    }
    /// Latest plan instructions.
    pub fn plan(&self) -> Option<&Value> {
        self.published.as_ref().map(|p| &p.energy_management_plan)
    }
    /// Latest optimization data frames.
    pub fn optimization_solution(&self) -> Option<&OptimizationSolution> {
        self.published.as_ref().map(|p| &p.optimization_solution)
    }
    /// Latest native optimization solution.
    pub fn ohmrakel42_solution(&self) -> Option<&Value> {
        self.published.as_ref().map(|p| &p.solution)
    }
    /// Plans of the heat sources actually scheduled.
    pub fn thermal_plans(&self) -> &[Value] {
        self.published.as_ref().map_or(&[], |p| &p.thermal_plans)
    }

    /// Round down in elapsed seconds from local midnight, retaining the repeated DST hour.
    ///
    /// # Errors
    /// An invalid interval or timestamp.
    pub fn set_start_datetime(&mut self, observation: DateTime, interval: i64) -> Result<DateTime> {
        let start = slot_start(&observation, interval)?;
        self.start = Some(start.clone());
        self.observation = Some(observation);
        let mut times = self
            .times
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        times.start.clone_from(&self.start);
        times.observation.clone_from(&self.observation);
        Ok(start)
    }

    /// Update one prediction provider, no other provider and no adapter
    /// (`update_prediction_provider`). A disabled provider is left alone unless it is forced.
    ///
    /// # Errors
    /// [`PREDICTION_UPDATE_ERROR`] if the provider fails. The cause is in [`Self::log`].
    pub fn update_prediction_provider(
        &mut self,
        config: &ConfigEos,
        measurement: &mut Measurement,
        services: &mut dyn Services,
        id: &str,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.log.clear();
        let _active = ActiveRun(self.times.clone());
        self.times.set_stage(Stage::ForecastRetrieval);
        let mut update = || {
            let interval = integer(section(config, "optimization")?, "interval_sec")?;
            let start = self.set_start_datetime(site_now(config)?, interval)?;
            // The results of the last run may depend on the former data.
            CacheEnergyManagementStore::clear(&self.cache);
            services.update_provider(config, id, &start, measurement, force_enable, force_update)
        };
        let updated = update();
        updated.map_err(|e| {
            // Not of a provider that the server has stopped.
            if check_stop(services).is_ok() {
                self.log
                    .push(format!("Prediction update failed - provider {id}:\n{e}"));
            }
            Error::new(
                PREDICTION_UPDATE_ERROR,
                format!("Prediction provider '{id}' failed, see the EOS log."),
            )
        })
    }

    /// Run once, returning a result only when this invocation published a plan.
    ///
    /// # Errors
    /// Invalid configuration, planning failure or a rejected pre-publication response.
    pub fn run(
        &mut self,
        config: &ConfigEos,
        measurement: &mut Measurement,
        services: &mut dyn Services,
        options: &RunOptions,
    ) -> Result<Option<&Published>> {
        self.run_with(Access::Read(config), measurement, services, options)
    }

    /// Run with adapters that write acquired values into configuration.
    ///
    /// # Errors
    /// The same errors as [Self::run].
    pub fn run_mut(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        services: &mut dyn Services,
        options: &RunOptions,
    ) -> Result<Option<&Published>> {
        self.run_with(Access::Write(config), measurement, services, options)
    }

    fn run_with(
        &mut self,
        access: Access<'_>,
        measurement: &mut Measurement,
        services: &mut dyn Services,
        options: &RunOptions,
    ) -> Result<Option<&Published>> {
        self.log.clear();
        self.failure = None;
        self.events.clear();
        let mode = match options.mode {
            Some(mode) => mode,
            None => field(section(access.config(), "ems")?, "mode")
                .str()
                .parse()?,
        };
        if mode == Mode::Disabled {
            return Ok(None);
        }
        let result = {
            let _active = ActiveRun(self.times.clone());
            self.events.push(Event::RunStarted);
            self.times.set_stage(Stage::DataAcquisition);
            let result = self
                .execute(access, measurement, services, options, mode)
                // A step that fails because the server refuses its requests is cancelled, too.
                .or_else(|error| check_stop(services).and(Err(error)));
            if let Err(error) = &result
                && error.class != CANCELLED_ERROR
            {
                let stage = self.stage();
                if stage == Stage::Optimization {
                    self.events.push(Event::OptimizationFailed);
                }
                self.failure = Some(Failure {
                    stage,
                    events: std::mem::take(&mut self.events),
                    error: error.clone(),
                });
            }
            result
        };
        if let Err(error) = &result
            && error.class != CANCELLED_ERROR
        {
            self.log
                .push(format!("Energy management run failed: {error}"));
        }
        Ok(if result? {
            self.published.as_ref()
        } else {
            None
        })
    }

    fn execute(
        &mut self,
        mut access: Access<'_>,
        measurement: &mut Measurement,
        services: &mut dyn Services,
        options: &RunOptions,
        mode: Mode,
    ) -> Result<bool> {
        let config = access.config();
        let observation = match &options.start_datetime {
            Some(dt) => dt.clone(),
            None => site_now(config)?,
        };
        let interval = integer(section(config, "optimization")?, "interval_sec")?;
        let mut start = self.set_start_datetime(observation.clone(), interval)?;
        CacheEnergyManagementStore::clear(&self.cache);
        check_stop(services)?;
        self.adapter(&mut access, services, &start, &observation, measurement)?;
        check_stop(services)?;
        let config = access.config();
        let acquired_interval = integer(section(config, "optimization")?, "interval_sec")?;
        if acquired_interval != interval {
            start = self.set_start_datetime(observation.clone(), acquired_interval)?;
        }
        // Acquisition can change the grid and devices. Check the settings the
        // planner will consume before even the best-effort provider refresh.
        let settings = if mode == Mode::Optimization {
            let settings = Settings::from_config(config)?;
            settings.validate_optimization_horizons(&mut self.log);
            let work = Workload::estimate(
                config,
                &settings.sizes,
                &start,
                &observation,
                &options.request.forecasts,
            )?;
            if let Some(message) = work.errors.into_iter().next() {
                return Err(Error::value(message));
            }
            self.log.extend(work.warnings);
            Some(settings)
        } else {
            None
        };
        self.times.set_stage(Stage::ForecastRetrieval);
        self.events.push(Event::PredictionStarted);
        let update = services.update_prediction_with_config(
            config,
            &start,
            measurement,
            options.force_enable,
            options.force_update,
        );
        check_stop(services)?;
        if let Err(e) = &update {
            self.events.push(Event::PredictionFailed);
            self.log.push(format!(
                "Prediction update failed - phase {}:\n{e}",
                self.stage().as_str()
            ));
        }
        let Some(settings) = settings else {
            if update.is_err() && options.mode == Some(Mode::Prediction) {
                return Err(Error::new(
                    PREDICTION_UPDATE_ERROR,
                    "At least one enabled prediction provider failed, see the EOS log. \
                     The other providers were updated.",
                ));
            }
            return Ok(false);
        };
        self.times.set_stage(Stage::Optimization);
        self.events.push(Event::OptimizationStarted);
        let began = DateTime::now(&TzArg::Local)?;
        let device_settings = section(config, "devices")?;
        if options.binary_discharge {
            for group in ["batteries", "electric_vehicles", "inverters"] {
                if matches!(field(device_settings,group), Value::Dict(items) if items.len()>1) {
                    return Err(Error::value(format!(
                        "/v1/optimize supports at most one device in devices.{group}. Use /v1/energy-management/run for multiple devices."
                    )));
                }
            }
        }
        let profiles = Arc::new(EosProfileStore::new(Arc::new(ProfileStore::new(
            field(section(config, "general")?, "data_folder_path").str(),
            &self.package_root,
        ))));
        let schedules = ApplianceSchedule::from_devices(device_settings)?;
        let devices = Devices::from_settings(
            device_settings,
            profiles.clone(),
            profiles,
            &ApplianceSchedule::as_settings(&schedules),
        )?;
        let inputs = &options.request;
        let readings = LiveMeasurements {
            store: RefCell::new(measurement),
            observation: &observation,
        };
        let mut prediction = Prediction {
            config,
            start: &start,
            measurement: &readings,
            services,
            updated: update.is_ok(),
        };
        let thermal = ThermalSettings::from_config(config, &self.package_root)?;
        let history = LiveThermal {
            config,
            measurements: &readings,
            history: &self.presence,
            cache: &self.cache,
            start: &start,
            absences: &inputs.absences,
        };
        // `general.timezone`: blocks without timezone are local time of the location.
        let site_zone = eos_config::general::timezone(section(config, "general")?)
            .map_err(|e| Error::value(e.message))?;
        let request = PlanningRequest {
            settings: &settings.request,
            sizes: &settings.sizes,
            start: &start,
            observation: &observation,
            supplied: &inputs.forecasts,
            devices: &devices,
            observations: &inputs.observations,
            max_age_seconds: settings.max_age_seconds,
            measurements: &readings,
            thermal: ThermalResolver {
                sources: &thermal.sources,
                zones: &thermal.zones,
                blocks: &inputs.blocks,
                age: thermal.age,
                allow_provisional: thermal.allow_provisional,
                data: Some(&history),
                timezone: site_zone.as_str_like(),
            },
            // The update above may have failed: planning tries once more.
            predictions_updated: false,
        };
        let mut frozen = StepClock::new(0.0, 0.0);
        let mut stoppable = prediction
            .services
            .stop()
            .map(|stop| StoppableClock::new(PerfCounter::new(), stop));
        let run = PlanningRun {
            previous: self.previous.as_ref(),
            changed_devices: &inputs.changed_devices,
            plan_ttl_seconds: settings.plan_ttl_seconds,
            clock: if self.frozen_search {
                Some(&mut frozen)
            } else {
                stoppable.as_mut().map(|clock| clock as &mut dyn Clock)
            },
        };
        let mut task = request.resolve(&mut prediction, &mut self.log)?;
        if options.binary_discharge {
            // Of the search only: the stored energy at the end is valued with the discharge
            // rates of the settings.
            task.search.battery_discharge_levels = vec![vec![1.0]; task.battery_ids.len()];
        }
        services.before_planning(&task)?;
        check_stop(services)?;
        // After the last check of the inputs: what fails from here on is not the user's error.
        self.events.push(Event::TaskResolved);
        let outcome = run_planning(task, run)?;
        check_stop(services)?;
        for warning in &outcome.task.warnings {
            match warning.code.as_str() {
                // Logged where the update failed.
                "prediction_update_failed" => {}
                "thermal_not_planned" => self.log.push(format!(
                    "Heat source {} is not planned, the other devices are: {}",
                    warning.devices.join(", "),
                    warning.message
                )),
                _ => self.log.push(warning.message.clone()),
            }
        }
        services.before_publish(&outcome)?;
        let ttl = settings.plan_ttl_seconds;
        let pause = float_of(field(section(config, "ems")?, "interval")).unwrap_or(300.0);
        if !outcome.thermal_plans.is_empty() && ttl as f64 <= pause {
            // The next run starts at the earliest one interval after the end of this one.
            self.log.push(format!(
                "The thermal plan is valid for {ttl} s, but the next run starts after {} s at \
                 the earliest. Set thermal.plan_ttl_seconds higher than ems.interval plus the \
                 duration of two runs.",
                format_g(pause)
            ));
        }
        self.previous = Some(warm_start_of(&outcome.task, &outcome.plan));
        self.published = Some(outcome.into_published());
        services.plan_committed();
        if let Some(url) = field(section(config, "ems")?, "notify_url")
            .as_str_like()
            .filter(|s| !s.is_empty())
        {
            let completed = DateTime::now(&TzArg::Local)?;
            let seconds = seconds_between(&completed, &began)?;
            let event = serde_json::json!({
                "event": "optimization_completed",
                "algorithm": "OHMRAKEL42",
                "completed_at": completed.to_iso8601_string()?,
                "duration_s": eos_numeric::py::round_digits(seconds, 1)
            });
            let result = services.notify(url, &event);
            let server = eos_log::address(url);
            match &result {
                Err(e) if !self.notify_failing => self
                    .log
                    .push(format!("Optimization notification to {server} failed: {e}")),
                Ok(()) if self.notify_failing => self.log.push(format!(
                    "Optimization notification to {server} works again."
                )),
                _ => {}
            }
            self.notify_failing = result.is_err();
        }
        check_stop(services)?;
        self.times.set_stage(Stage::ControlDispatch);
        self.adapter(&mut access, services, &start, &observation, measurement)?;
        self.last_run = Some(DateTime::now(&TzArg::Local)?);
        self.times
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .last_run
            .clone_from(&self.last_run);
        Ok(true)
    }

    /// Runs the adapters of the stage. Their failures are noted and do not end the run, only
    /// the stop of the server does.
    fn adapter(
        &mut self,
        access: &mut Access<'_>,
        services: &mut dyn Services,
        start: &DateTime,
        observation: &DateTime,
        measurement: &mut Measurement,
    ) -> Result<()> {
        let result = match access {
            Access::Read(_) => {
                services.adapter(self.stage(), start, measurement, self.published.as_ref())
            }
            Access::Write(config) => services.adapter_mut(
                config,
                self.stage(),
                start,
                observation,
                measurement,
                self.published.as_ref(),
            ),
        };
        if let Err(e) = result {
            if e.class == CANCELLED_ERROR {
                return Err(e);
            }
            self.events.push(match self.stage() {
                Stage::ControlDispatch => Event::DispatchFailed,
                _ => Event::AcquisitionFailed,
            });
            self.log.push(format!(
                "Adapter update failed - phase {}:\n{e}",
                self.stage().as_str()
            ));
        }
        Ok(())
    }
}

/// The `manage_energy` job of `server/retentionmanager.py` for callers without a scheduler.
#[derive(Default)]
pub struct Schedule {
    /// Monotonic time at completion, including failed attempts. Due at once before the first.
    pub last_run_at: Option<f64>,
    /// Number of completed attempts.
    pub run_count: u64,
}
impl Schedule {
    /// Run the job when due, rereading the interval on every tick.
    ///
    /// # Errors
    /// A configuration or planning error, after recording the attempt.
    pub fn tick(
        &mut self,
        clock: impl Fn() -> f64,
        ems: &mut EnergyManagement,
        config: &ConfigEos,
        measurement: &mut Measurement,
        services: &mut dyn Services,
    ) -> Result<bool> {
        self.tick_with(clock, ems, Access::Read(config), measurement, services)
    }

    /// Run the scheduled job with adapters that update configuration.
    ///
    /// # Errors
    /// The same errors as [Self::tick].
    pub fn tick_mut(
        &mut self,
        clock: impl Fn() -> f64,
        ems: &mut EnergyManagement,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        services: &mut dyn Services,
    ) -> Result<bool> {
        self.tick_with(clock, ems, Access::Write(config), measurement, services)
    }

    fn tick_with(
        &mut self,
        clock: impl Fn() -> f64,
        ems: &mut EnergyManagement,
        access: Access<'_>,
        measurement: &mut Measurement,
        services: &mut dyn Services,
    ) -> Result<bool> {
        let Some(interval) = float_of(field(section(access.config(), "ems")?, "interval")) else {
            return Ok(false);
        };
        let interval = if interval == 0.0 { 300.0 } else { interval };
        if self
            .last_run_at
            .is_some_and(|last| clock() - last < interval)
        {
            return Ok(false);
        }
        let result = ems.run_with(access, measurement, services, &RunOptions::default());
        self.last_run_at = Some(clock());
        self.run_count = self.run_count.saturating_add(1);
        result.map(|_| true)
    }
}
