//! `core/emsdiagnostics.py`: a local report of a failed energy management run, and the REST
//! routes that list and return the reports.
//!
//! A report is a JSON file `<output folder>/ems-reports/<uuid4>.json` that the user can read
//! and share. It names the class of the error, the stage and events of the run and the
//! settings without location, addresses, accounts, names and secrets. It holds no message of
//! an error, which can quote any of them. The newest [`REPORT_LIMIT`] are kept.
//!
//! The run itself knows nothing of reports: `eos_ems` leaves a [`Failure`], [`Diagnostics`]
//! decides whether it is worth one, and the server adds the id to the answer. So a report
//! that cannot be written never changes the result of a run.

mod files;
mod rest;
mod snapshot;

use std::io;

use eos_config::config::ConfigEos;
use eos_ems::{Error, Failure, Stage};
use eos_pydantic::{
    serialize::{DumpOptions, model_dump_json},
    uuid::Uuid,
    value::Value,
};
use eos_pydantic_time::objects::from_datetime;
use eos_time::{datetime::DateTime, tz::TzArg};

pub use files::{
    MAX_REPORT_BYTES, REPORT_LIMIT, Summary, list_reports, load_report, output_folder,
    report_directory,
};
pub use rest::handle;
pub use snapshot::config_snapshot;

/// Masks the secrets of a tree (`server/rest/secrets.py`), `None` if it cannot.
pub type Redact<'a> = &'a dyn Fn(&Value) -> Option<Value>;

/// Valid slots per series in one window of the forecasts (`ForecastCoverageWindow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoverageWindow {
    /// Slots of the window.
    pub requested_slots: i64,
    /// Valid slots of the PV forecast.
    pub pv: i64,
    /// Valid slots of the load forecast.
    pub load: i64,
    /// Valid slots of the import price.
    pub import_price: i64,
    /// Valid slots of the feed-in tariff.
    pub feed_in_tariff: i64,
}

impl CoverageWindow {
    fn series(&self) -> [i64; 4] {
        [self.pv, self.load, self.import_price, self.feed_in_tariff]
    }

    fn value(&self) -> Value {
        snapshot::dict(vec![
            ("requested_slots", self.requested_slots.into()),
            ("pv", self.pv.into()),
            ("load", self.load.into()),
            ("import_price", self.import_price.into()),
            ("feed_in_tariff", self.feed_in_tariff.into()),
        ])
    }
}

/// Coverage of the control horizon and of the requested tail (`ForecastCoverage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coverage {
    /// The control horizon.
    pub control: CoverageWindow,
    /// The requested tail.
    pub tail: CoverageWindow,
}

/// `PLANNING_REJECTIONS` and `PredictionUpdateError` with their subclasses, which `except`
/// catches too: the answer tells the user what to change, a report would add nothing. The
/// golden case `diagnose` has every subclass of the reference.
const EXPECTED: [&str; 5] = [
    "PlanningRejection",
    "LegacyRepresentationError",
    "BatteryResolutionError",
    "BatterySocRangeError",
    eos_ems::PREDICTION_UPDATE_ERROR,
];

fn is_value_error(error: &Error) -> bool {
    error.is_value_error() || matches!(error.class, "ValidationError" | "ForecastCoverageError")
}

/// Decides which failed runs get a report (`EnergyManagement._diagnose_run`).
#[derive(Debug, Default)]
pub struct Diagnostics {
    /// `_reported_forecast_gap`: the incomplete series of the last scheduled run.
    reported_gap: Option<[bool; 4]>,
}

impl Diagnostics {
    /// Take note of the end of a run. `save` is called if the failure is worth a report.
    ///
    /// Invalid settings, inputs and forecasts get none, as the message of the error says what
    /// is wrong. Only a scheduled run, whose error nobody sees, gets one for a gap in the
    /// forecasts (`coverage`), once until other series are incomplete or a run ends otherwise.
    ///
    /// `None` without a report, else what `save` returned.
    pub fn finished<T, E>(
        &mut self,
        failure: Option<&Failure>,
        coverage: Option<&Coverage>,
        scheduled: bool,
        save: impl FnOnce(&Failure, Option<&Coverage>) -> Result<T, E>,
    ) -> Option<Result<T, E>> {
        let last = self.reported_gap;
        if scheduled {
            self.reported_gap = None;
        }
        let failure = failure?;
        if EXPECTED.contains(&failure.error.class) {
            return None;
        }
        let input = is_value_error(&failure.error)
            && !failure.events.contains(&eos_ems::Event::TaskResolved);
        let coverage = coverage.filter(|_| input);
        if input && !(scheduled && coverage.is_some()) {
            return None;
        }
        let gap = coverage.map(|coverage| {
            let window = &coverage.control;
            window.series().map(|valid| valid < window.requested_slots)
        });
        let saved = (gap.is_none() || gap != last).then(|| save(failure, coverage));
        if scheduled && !matches!(saved, Some(Err(_))) {
            self.reported_gap = gap;
        }
        saved
    }
}

fn failed(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// `save_report`: write the report of a failed run and return its id. `warn` gets what went
/// wrong while old reports were removed.
///
/// # Errors
/// No output folder, a report folder that is a link, settings that cannot be masked, a report
/// larger than [`MAX_REPORT_BYTES`] or a file that cannot be written.
pub fn save_report(
    failure: &Failure,
    coverage: Option<&Coverage>,
    config: &ConfigEos,
    version: &str,
    redact: Redact<'_>,
    warn: &mut dyn FnMut(&'static str),
) -> io::Result<Uuid> {
    let id = Uuid::parse_str(&eos_coremodel::pydantic::uuid4()).map_err(failed)?;
    let now = DateTime::now(&TzArg::Name("UTC".into())).map_err(|error| failed(error.message))?;
    let class = || Value::from(failure.error.class);
    let mut report = vec![
        ("report_id", id.hyphenated().into()),
        ("timestamp", from_datetime(now)),
        ("eos", version.into()),
        // A required text of the reference's report. There is no Python here.
        ("python", "none (Wattwerk)".into()),
        ("os", "Linux".into()),
        ("os_release", files::os_release().into()),
        ("operation", "energy-management".into()),
        ("stage", failure.stage.as_str().into()),
        ("error", class()),
        (
            "events",
            Value::List(
                failure
                    .events
                    .iter()
                    .map(|event| event.as_str().into())
                    .collect(),
            ),
        ),
        ("config", config_snapshot(config, redact)?),
        // The errors of the port carry no frames.
        (
            "traceback",
            Value::List(vec![snapshot::dict(vec![
                ("error", class()),
                ("frames", Value::List(Vec::new())),
            ])]),
        ),
    ];
    if failure.stage == Stage::Optimization {
        let setting = |path: &str| config.get_nested_value(path).map_err(failed);
        report.extend([
            ("algorithm", "OHMRAKEL42".into()),
            ("horizon_hours", setting("optimization/horizon_hours")?),
            ("interval_seconds", setting("optimization/interval_sec")?),
        ]);
    }
    if let Some(coverage) = coverage {
        report.push((
            "forecast_coverage",
            snapshot::dict(vec![
                ("control", coverage.control.value()),
                ("tail", coverage.tail.value()),
            ]),
        ));
    }
    report.retain(|(_, value)| !matches!(value, Value::None));
    let text = model_dump_json(&snapshot::dict(report), &DumpOptions::default(), Some(2))
        .map_err(failed)?;
    files::store(output_folder(config).as_deref(), &id, text.as_bytes(), warn)?;
    Ok(id)
}
