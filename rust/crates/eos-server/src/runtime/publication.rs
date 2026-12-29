//! Published GETs of server/eos.py. The worker renders these with the same
//! handlers as ordinary requests, including masking configuration secrets.
//! Leave Raised values intact for the router to attach the request's instance.

use super::{Application, HandlerResult, Probe, Raised, Request, RouteRow, RunChanges, Scope};
use eos_http::{
    app::{Reply, ResponseModel},
    encode::render_reply,
    eosroutes::ROUTES,
    log::{Level, LogRecord},
};
use eos_time::datetime::DateTime;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::watch;

#[derive(Clone, Default)]
struct Snapshot {
    replies: BTreeMap<&'static str, Arc<HandlerResult>>,
    completed: Option<DateTime>,
}

/// Only the owner commits. Probes keep their own read handles.
#[derive(Default)]
pub(super) struct Publication(watch::Sender<Snapshot>);

impl Publication {
    pub(super) fn completion(&self) -> impl Fn() -> Option<DateTime> + Send + Sync + use<> {
        let snapshots = self.0.subscribe();
        move || snapshots.borrow().completed.clone()
    }

    pub(super) fn probes(&self) -> Vec<(&'static str, Probe)> {
        self.0
            .borrow()
            .replies
            .keys()
            .map(|&name| {
                let snapshots = self.0.subscribe();
                let probe: Probe = Arc::new(move || {
                    // Release the watch lock before copying the selected HTTP body.
                    let reply = snapshots
                        .borrow()
                        .replies
                        .get(name)
                        .cloned()
                        .ok_or_else(|| {
                            Raised::other("RuntimeError", "Missing published response")
                        })?;
                    (*reply).clone()
                });
                (name, probe)
            })
            .collect()
    }
}

type Response<'a> = (&'a RouteRow, &'a HandlerResult);

pub(super) enum Outcome<'a> {
    Startup,
    Finished {
        settings_changed: bool,
        changes: RunChanges,
        response: Option<Response<'a>>,
    },
}

fn config_write(row: &RouteRow) -> bool {
    row.0 != "GET" && row.1.starts_with("/v1/config")
}

impl Application {
    /// A notification may trigger an immediate GET. Queue it only after
    /// readers can see the plan and its corresponding runtime revision.
    pub(super) fn commit(&mut self, outcome: Outcome<'_>) {
        let Outcome::Finished {
            settings_changed,
            changes,
            response,
        } = outcome
        else {
            self.publish_snapshot(true, true, None, None);
            self.settings_stored();
            self.monitor.set("storage", self.data.status(&self.config));
            return;
        };

        // Profiles, adapter readings and solution columns affect computed
        // settings even when the generation is unchanged or planning failed.
        let edited = response.is_some_and(|(row, reply)| {
            reply.is_ok()
                && (config_write(row) || matches!(row.2, "put_profile" | "delete_profile"))
        });
        if settings_changed || changes.adapter_settings || changes.published || edited {
            // Computed settings can ask Home Assistant.
            self.while_offered(Scope::Everything, true, |app| {
                app.publish_snapshot(
                    settings_changed,
                    changes.published,
                    response,
                    changes.delivery_errors,
                );
            });
        }
        self.settings_stored();
        self.monitor.set("storage", self.data.status(&self.config));
        let providers = self
            .data
            .prediction
            .observations(&self.config)
            .map(|(id, at, failure)| {
                serde_json::json!({
                    "id": id,
                    "updated_at": at.and_then(|t| crate::admin::timestamp(Some(t)).ok()),
                    "failure": failure
                })
            })
            .collect::<Vec<_>>();
        self.monitor
            .set("providers", serde_json::Value::Array(providers));
        if let Some((url, event)) = changes.notification
            && self.connections.notifications.submit(&url, &event).is_err()
        {
            self.connections.log.log(LogRecord::loguru(
                Level::Warning,
                "Optimization notification queue unavailable",
            ));
        }
    }

    /// Tells what the configuration file holds now, after a load or a save.
    fn settings_stored(&mut self) {
        let stored = self.config.stored().cloned();
        self.monitor.checkpoint.settings_stored(stored.clone());
        // Saving a file that could not be loaded starts the automatic saves again.
        if stored != self.stored_text {
            self.stored_text = stored;
            let autosaves = self.autosaves();
            let shown = self.settings_text.clone();
            self.monitor.checkpoint.settings_shown(shown, autosaves);
        }
    }

    /// Whether the automatic save is on and its file would give the settings in effect.
    fn autosaves(&mut self) -> bool {
        self.config.planning_block().is_none()
            && matches!(self.config.pending_autosave(), Ok(Some(save))
                if save.stored().is_some() && save.stored() == self.settings_text.as_ref())
    }

    fn publish_snapshot(
        &mut self,
        settings: bool,
        plan: bool,
        response: Option<Response<'_>>,
        delivery_errors: Option<usize>,
    ) {
        let enabled = self.data.prediction.enabled_provider_ids(&self.config);
        let capabilities = self
            .data
            .prediction
            .provider_ids()
            .into_iter()
            .map(|id| {
                serde_json::json!({"id": id, "enabled": enabled.contains(&id),
                "import": eos_prediction::supports_import(id),
                "price_history": eos_prediction::uses_price_history(id)})
            })
            .collect();
        let mut next = self.published.0.borrow().clone();
        for row in ROUTES {
            let update = match row.2 {
                "fastapi_config_get"
                | "fastapi_measurement_keys_get"
                | "fastapi_prediction_keys_get" => true,
                "fastapi_energy_management_plan_get"
                | "fastapi_energy_management_thermal_plan_get"
                | "fastapi_energy_management_optimization_solution_get"
                | "fastapi_energy_management_optimization_solution_algorithm_get" => plan,
                _ => false,
            };
            if !update {
                continue;
            }
            // Config writes and native runs already produced the GET body.
            let reply = match response {
                Some((source, Ok(Reply::Response(body))))
                    if (row.2 == "fastapi_config_get" && config_write(source))
                        || (row.2 == "fastapi_energy_management_plan_get"
                            && source.2 == "fastapi_energy_management_run_post") =>
                {
                    Ok(Reply::Response(body.clone()))
                }
                _ => self
                    .dispatch(row, Request::default(), &mut RunChanges::default())
                    .and_then(|reply| render_reply(reply, &ResponseModel::None, row.2))
                    .map(Reply::Response),
            };
            next.replies.insert(row.2, Arc::new(reply));
        }
        next.completed = self.ems.last_run_datetime().cloned();
        let completed = next
            .completed
            .as_ref()
            .and_then(|d| crate::admin::timestamp(Some(d)).ok());
        if settings {
            self.settings_text = self.config.in_effect();
        }
        let shown = self.settings_text.clone();
        let autosaves = if settings {
            self.autosaves()
        } else {
            self.monitor.checkpoint.settings_autosave()
        };
        self.monitor
            .publication(completed, capabilities, delivery_errors, || {
                self.published.0.send_replace(next);
                self.monitor.checkpoint.settings_shown(shown, autosaves);
            });
    }
}
