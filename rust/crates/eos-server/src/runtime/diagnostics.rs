//! Reports of failed energy management runs: see `eos_diagnostics`.

use eos_diagnostics::{handle, output_folder, save_report};
use eos_http::{
    app::HandlerResult,
    eosroutes::RouteRow,
    log::Level,
    problem::{Exception, Raised},
    request::Request,
};

use super::Application;
use crate::{secrets::redact, startup::EOS_VERSION};

impl Application {
    /// The routes that list and return the reports.
    pub(super) fn reports(&self, row: &RouteRow, request: &Request) -> HandlerResult {
        handle(
            row,
            request,
            output_folder(&self.config).as_deref(),
            &mut |message| self.log.event(Level::Warning, message),
        )
    }

    /// Save a report of the last run if it failed unexpectedly, and return its id. A report
    /// that cannot be saved is only logged.
    pub(super) fn report_run(&mut self, scheduled: bool) -> Option<String> {
        let failure = self.ems.take_failure();
        // The counts of the valid forecast slots come with a `ForecastCoverageError` of the
        // planning.
        let coverage = failure
            .as_ref()
            .and_then(|failure| failure.error.coverage.as_deref());
        let (config, log) = (&self.config, &self.log);
        let saved = self.diagnostics.finished(
            failure.as_ref(),
            coverage,
            scheduled,
            |failure, coverage| {
                save_report(
                    failure,
                    coverage,
                    config,
                    EOS_VERSION,
                    &|settings| redact(settings).ok(),
                    &mut |message| log.event(Level::Warning, message),
                )
            },
        )?;
        match saved {
            Ok(id) => {
                self.log.ems_report(id);
                Some(id.hyphenated())
            }
            Err(_) => {
                self.log
                    .event(Level::Warning, "Could not save EMS diagnostic report");
                None
            }
        }
    }

    /// Add the id of the report to the answer of a request whose run failed.
    pub(super) fn diagnose(&mut self, reply: HandlerResult) -> HandlerResult {
        let error = self.ems.failure().map(|failure| failure.error.clone());
        let id = self.report_run(false);
        reply.map_err(|mut raised| {
            if let (Some(id), Some(error)) = (id, error) {
                match &mut raised {
                    Raised::Problem(problem) => {
                        problem.cause = Some(Exception::new(error.class, &error.message));
                        problem.report_id = Some(id);
                    }
                    Raised::Other(exception) => exception.report_id = Some(id),
                    _ => {}
                }
            }
            raised
        })
    }
}
