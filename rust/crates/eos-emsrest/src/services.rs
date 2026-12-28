//! Publication of historical solution formats for every configured EMS run.

use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_ems::{Published, Result, Services, Stage};
use eos_legacy::{Compatibility, Legacy};
use eos_optimization::{forecast::RawSeries, solution::PlanningOutcome};
use eos_time::datetime::DateTime;

/// Wrap the worker's services for a scheduled run. Share the same legacy store
/// with [crate::handle], which installs its own wrapper for HTTP runs.
pub fn with_legacy<'a>(
    services: &'a mut dyn Services,
    legacy: &'a mut Legacy,
) -> impl Services + 'a {
    Publishing {
        services,
        legacy,
        compatibility: None,
    }
}

pub(crate) struct Publishing<'a> {
    pub services: &'a mut dyn Services,
    pub legacy: &'a mut Legacy,
    pub compatibility: Option<Compatibility>,
}

impl Services for Publishing<'_> {
    fn adapter_mut(
        &mut self,
        config: &mut ConfigEos,
        stage: Stage,
        start: &DateTime,
        observation: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        published: Option<&Published>,
    ) -> Result<()> {
        self.services.adapter_mut(
            config,
            stage,
            start,
            observation,
            measurement,
            force_enable,
            published,
        )
    }

    fn adapter(
        &mut self,
        stage: Stage,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        published: Option<&Published>,
    ) -> Result<()> {
        self.services
            .adapter(stage, start, measurement, force_enable, published)
    }

    fn update_prediction_with_config(
        &mut self,
        config: &ConfigEos,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.services.update_prediction_with_config(
            config,
            start,
            measurement,
            force_enable,
            force_update,
        )
    }

    fn raw_series_with_config(
        &mut self,
        config: &ConfigEos,
        key: &str,
    ) -> Result<Option<RawSeries>> {
        self.services.raw_series_with_config(config, key)
    }

    fn update_prediction(
        &mut self,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.services
            .update_prediction(start, measurement, force_enable, force_update)
    }

    fn update_provider(
        &mut self,
        config: &ConfigEos,
        id: &str,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.services
            .update_provider(config, id, start, measurement, force_enable, force_update)
    }

    fn raw_series(&mut self, key: &str) -> Result<Option<RawSeries>> {
        self.services.raw_series(key)
    }

    fn before_planning(&mut self, task: &eos_optimization::task::PlanningTask<'_>) -> Result<()> {
        self.services.before_planning(task)?;
        if self.compatibility.is_some() {
            Compatibility::check(task)?;
        }
        Ok(())
    }

    fn before_publish(&mut self, outcome: &PlanningOutcome<'_>) -> Result<()> {
        // A veto must leave the previous HTTP snapshots intact.
        self.services.before_publish(outcome)?;
        self.legacy
            .before_publish(outcome, self.compatibility.as_ref())
    }

    fn plan_committed(&mut self) {
        self.services.plan_committed();
    }

    fn notify(&mut self, url: &str, event: &serde_json::Value) -> Result<()> {
        self.services.notify(url, event)
    }

    fn stop(&self) -> Option<eos_ems::Stop> {
        self.services.stop()
    }
}
