//! Compatibility contracts of `server/rest` over the real OHMRAKEL42 planner.
//!
//! The EMS owner keeps one [Legacy] for the application lifetime. Hourly requests
//! never modify EMS state. Each successful configured run supersedes the last
//! hourly solution, but only another hourly request replaces the hourly report.

mod legacysolution;
mod optimizecompat;
mod optimizecompatmodels;
mod optimizereport;

use eos_optimization::{
    Error, Result,
    planner::{PlanningRun, run_planning},
    solution::PlanningOutcome,
};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use legacysolution::{configured, genetic0, hourly_snapshot, response};
pub use optimizecompat::Compatibility;
use optimizecompat::{hourly_start, hourly_task};
use optimizecompatmodels::{CONTROLS, RESULTS, aliases};
pub use optimizecompatmodels::{configured_request, hourly_request};
use optimizereport::Report;

/// Published compatibility responses, including conversion errors for native plans
/// that the historical formats cannot express.
#[derive(Default)]
pub struct Legacy {
    genetic: Option<Result<Value>>,
    genetic0: Option<Result<Value>>,
    configured_report: Option<Report>,
    hourly_report: Option<Report>,
}

impl Legacy {
    /// Plan a validated hourly body on a blocking worker, using the configured local clock.
    /// Failure leaves the previous readback and both reports intact.
    pub fn optimize_hourly(
        &mut self,
        body: &Value,
        now: &DateTime,
        start_hour: Option<i64>,
    ) -> Result<Value> {
        let start = hourly_start(now, start_hour)?;
        let (task, outside) = hourly_task(body, &start)?;
        let outcome = run_planning(
            task,
            PlanningRun {
                previous: None,
                changed_devices: &[],
                plan_ttl_seconds: 1800,
                clock: None,
            },
        )?;
        let mut post = response(&outcome, start.n.hour as usize, outside)?;
        if let Some(Value::Dict(result)) = post.get_mut(&"result".into()) {
            aliases(result, &RESULTS);
        }
        self.genetic0 = Some(hourly_snapshot(body, post.clone(), start.n.hour as usize));
        self.hourly_report = Some(Report::new(&outcome, true));
        aliases(&mut post, &CONTROLS);
        Ok(Value::Dict(post))
    }

    /// Last step of EMS before publication. Pass compatibility overrides only for
    /// /v1/optimize. Other runs can publish even when a legacy GET will return 409.
    pub fn before_publish(
        &mut self,
        outcome: &PlanningOutcome<'_>,
        compatibility: Option<&Compatibility>,
    ) -> Result<()> {
        if compatibility.is_some() {
            Compatibility::check(&outcome.task)?;
        }
        let genetic = configured(outcome, compatibility).and_then(|value| {
            if compatibility.is_some() {
                eos_pydantic::serialize::model_dump_json(&value, &Default::default(), None)
                    .map_err(|error| Error::new("PydanticSerializationError", error.message))?;
            }
            Ok(value)
        });
        if compatibility.is_some()
            && let Err(error) = &genetic
        {
            if error.class == "LegacyRepresentationError" {
                return Err(error.clone());
            }
            return Err(Error::value(format!(
                "The response for the plan is not valid ({}).",
                error.class
            )));
        }
        self.genetic0 = Some(match &genetic {
            Ok(result) => genetic0(outcome, result),
            Err(e) => Err(e.clone()),
        });
        self.genetic = Some(genetic);
        self.configured_report = Some(Report::new(outcome, false));
        Ok(())
    }

    /// GENETIC for the latest configured run, or None before any such run.
    pub fn genetic(&self) -> Result<Option<&Value>> {
        self.genetic
            .as_ref()
            .map(Result::as_ref)
            .transpose()
            .map_err(Clone::clone)
    }
    /// GENETIC0 for the latest successful run of either kind.
    pub fn genetic0(&self) -> Result<Option<&Value>> {
        self.genetic0
            .as_ref()
            .map(Result::as_ref)
            .transpose()
            .map_err(Clone::clone)
    }
    /// Render optimization-genetic.pdf on first access after a configured run.
    ///
    /// # Errors
    /// Returns a rendering error without changing the published result.
    pub fn configured_pdf(&self) -> Result<Option<&[u8]>> {
        self.configured_report.as_ref().map(Report::pdf).transpose()
    }
    /// Render optimization-report.pdf on first access after an hourly run.
    ///
    /// # Errors
    /// Returns a rendering error without changing the published result.
    pub fn hourly_pdf(&self) -> Result<Option<&[u8]>> {
        self.hourly_report.as_ref().map(Report::pdf).transpose()
    }
}
