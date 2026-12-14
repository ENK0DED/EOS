//! Published GETs of server/eos.py. The worker renders these with the same
//! handlers as ordinary requests, including masking configuration secrets.
//! Leave Raised values intact for the router to attach the request's instance.

use super::{Application, HandlerResult, Probe, Raised, Request, RouteRow, RunChanges};
use eos_http::{
    app::{Reply, ResponseModel},
    encode::render_reply,
    eosroutes::ROUTES,
};
use eos_time::datetime::DateTime;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::watch;

#[derive(Clone, Default)]
pub(super) struct Snapshot {
    replies: BTreeMap<&'static str, Arc<HandlerResult>>,
    pub(super) completed: Option<DateTime>,
}

impl Snapshot {
    pub(super) fn probes(&self, source: &watch::Sender<Self>) -> Vec<(&'static str, Probe)> {
        self.replies
            .keys()
            .map(|&name| {
                let snapshots = source.subscribe();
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

impl Application {
    pub(super) fn publish(
        &mut self,
        config: bool,
        plan: bool,
        response: Option<(&RouteRow, &HandlerResult)>,
    ) {
        if !config && !plan {
            return;
        }
        let mut next = self.published.borrow().clone();
        for row in ROUTES {
            let update = match row.2 {
                "fastapi_config_get"
                | "fastapi_measurement_keys_get"
                | "fastapi_prediction_keys_get" => config,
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
                    if (row.2 == "fastapi_config_get"
                        && source.1.starts_with("/v1/config")
                        && source.0 != "GET")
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
        self.monitor.publication(|| {
            self.published.send_replace(next);
        });
        self.monitor
            .set("last_run_at", serde_json::json!(completed));
    }
}
