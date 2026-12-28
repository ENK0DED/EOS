//! Read-only runtime observations. None of the live providers are borrowed by HTTP readers.
use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::RouteRow,
    problem::{EosProblem, HttpException, Raised},
    request::Request,
    response::Response,
    retention::RetentionManager,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, Weak},
};

#[derive(Default)]
struct State {
    status: Value,
    times: eos_ems::RunTimes,
    operations: VecDeque<Value>,
    unsaved: BTreeSet<&'static str>,
    scheduler: Weak<RetentionManager>,
    /// A stop was requested: no new operation is accepted.
    draining: bool,
    /// The server has stopped: accepted operations that did not start are refused.
    stopped: bool,
    revision: u64,
}

enum AdapterPhase {
    Acquisition,
    Dispatch,
}

impl State {
    fn adapter_result(&mut self, phase: AdapterPhase, errors: usize) {
        let (count, success) = match phase {
            AdapterPhase::Acquisition => ("mapping_errors", "last_acquisition_at"),
            AdapterPhase::Dispatch => ("dispatch_errors", "last_dispatch_at"),
        };
        self.status[count] = json!(errors);
        if errors == 0 {
            self.status[success] = json!(timestamp());
        }
    }
}

/// Small shared state for probes, bounded independently of queued requests.
#[derive(Clone, Default)]
pub struct Monitor(Arc<Mutex<State>>);

pub(crate) fn reply(value: &Value) -> HandlerResult {
    Ok(Reply::Response(Response::json_bytes(
        200,
        serde_json::to_vec(value)
            .map_err(|_| Raised::other("RuntimeError", "Invalid runtime data"))?,
        &[("cache-control", "no-store")],
    )))
}

fn timestamp() -> Option<String> {
    crate::admin::timestamp(None).ok()
}

impl Monitor {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(crate) fn increment(&self, key: &str) {
        let mut state = self.lock();
        state.status[key] = json!(
            state.status[key]
                .as_u64()
                .unwrap_or_default()
                .saturating_add(1)
        );
    }
    pub(crate) fn set(&self, key: &str, value: Value) {
        self.lock().status[key] = value;
    }
    pub(crate) fn observe_run(&self, times: eos_ems::RunTimes) {
        self.lock().times = times;
    }
    pub(crate) fn scheduler(&self, s: &Arc<RetentionManager>) {
        self.lock().scheduler = Arc::downgrade(s);
    }
    /// Refuse new operations. The accepted ones still run while the server stops.
    pub(crate) fn drain(&self) {
        self.lock().draining = true;
    }
    /// Refuse the accepted operations that did not start, so the state can be saved.
    pub(crate) fn stop(&self) {
        let mut state = self.lock();
        state.draining = true;
        state.stopped = true;
    }
    pub(crate) fn draining(&self) -> bool {
        self.lock().draining
    }
    /// Acquisition is visible immediately. Dispatch must wait for its plan.
    pub(crate) fn acquisition(&self, errors: usize) {
        self.lock()
            .adapter_result(AdapterPhase::Acquisition, errors);
    }
    pub(crate) fn publication(
        &self,
        completed: Option<String>,
        capabilities: Vec<Value>,
        delivery_errors: Option<usize>,
        publish: impl FnOnce(),
    ) {
        let mut state = self.lock();
        publish();
        state.revision += 1;
        if let Some(errors) = delivery_errors {
            state.adapter_result(AdapterPhase::Dispatch, errors);
        }
        state.status["provider_capabilities"] = Value::Array(capabilities);
        state.status["revision"] = json!(state.revision);
        state.status["last_run_at"] = json!(completed);
    }
    /// The outcome of the last save of a part of the state. A success of one part does not
    /// hide the failure of another.
    pub(crate) fn saved(&self, part: &'static str, ok: bool) {
        let mut state = self.lock();
        if ok {
            state.unsaved.remove(part);
        } else {
            state.unsaved.insert(part);
        }
        let complete = state.unsaved.is_empty();
        state.status["save_failed"] = json!(!complete);
        if complete {
            state.status["last_save_at"] = json!(timestamp());
        }
    }
    pub(crate) fn status(&self, queued: usize) -> HandlerResult {
        let state = self.lock();
        let mut value = state.status.clone();
        value["draining"] = json!(state.draining);
        value["queued"] = json!(queued);
        value["operations"] = json!(state.operations.iter().rev().take(16).collect::<Vec<_>>());
        let manager = state.scheduler.upgrade();
        let times = state.times.clone();
        drop(state);
        value["stage"] = json!(times.stage().as_str());
        value["jobs"] = manager.map_or_else(|| json!([]), |m| m.diagnostics());
        reply(&value)
    }
    pub(crate) fn lookup(&self, id: &str) -> HandlerResult {
        let state = self.lock();
        let row = state.operations.iter().find(|row| row["id"] == id).ok_or_else(|| {
            EosProblem::new(404, "Unknown operation",
                "Check the current state before retrying. This process has no receipt for that ID.")
        })?;
        reply(row)
    }
    /// Accept only after queue capacity is available. The returned receipt
    /// stays pending until the owner runs the job or the queue drops it.
    pub(crate) fn begin(&self, row: &RouteRow, request: &Request) -> Result<Operation, Raised> {
        let id = (row.0 != "GET")
            .then(|| request.header("idempotency-key"))
            .flatten();
        let mut state = self.lock();
        if state.draining {
            return Err(HttpException::new(503, "Server stopping").into());
        }
        if let Some(key) = &id {
            state.reserve(key, row.2)?;
        }
        let label = match (row.0, row.1) {
            (
                "POST",
                path @ ("/v1/energy-management/run"
                | "/v1/optimize"
                | "/optimize"
                | "/v1/prediction/update"
                | "/v1/prediction/update/{provider_id}"),
            ) => Some(path),
            _ => None,
        };
        Ok(Operation {
            monitor: self.clone(),
            id,
            label,
            active: false,
            succeeded: false,
        })
    }

    /// The scheduler is already on the owner thread and has no HTTP receipt.
    pub(crate) fn scheduled(&self) -> Operation {
        let mut operation = Operation {
            monitor: self.clone(),
            id: None,
            label: Some("scheduled"),
            active: false,
            succeeded: false,
        };
        operation.start();
        operation
    }
}

impl State {
    fn reserve(&mut self, id: &str, name: &str) -> Result<(), Raised> {
        if !(8..=80).contains(&id.len())
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(EosProblem::new(
                422,
                "Invalid operation ID",
                "Use 8–80 letters, digits, hyphens or underscores.",
            )
            .into());
        }
        if self.operations.iter().any(|r| r["id"] == id) {
            return Err(EosProblem::new(
                409,
                "Operation already accepted",
                "Read GET /v1/operations/{id} before submitting new work.",
            )
            .into());
        }
        if self.operations.len() >= 128 {
            let i = self
                .operations
                .iter()
                .position(|row| !row["finished_at"].is_null())
                .ok_or_else(|| {
                    EosProblem::new(
                        503,
                        "Too many operations",
                        "Wait for active operations to finish.",
                    )
                })?;
            self.operations.remove(i);
        }
        self.operations.push_back(json!({"id":id,"operation":name,"state":"queued","accepted_at":timestamp(),"finished_at":null}));
        Ok(())
    }
    fn receipt(&mut self, id: &str) -> Option<&mut Value> {
        self.operations.iter_mut().find(|r| r["id"] == id)
    }
}

/// A queued job owns its receipt. Only the single owner thread starts a job,
/// and dropping an unstarted job must never clear another job's label.
#[must_use]
pub(crate) struct Operation {
    monitor: Monitor,
    id: Option<String>,
    label: Option<&'static str>,
    active: bool,
    succeeded: bool,
}

impl Operation {
    fn start(&mut self) {
        if self.label.is_none() && self.id.is_none() {
            return;
        }
        let mut state = self.monitor.lock();
        if let Some(label) = self.label {
            state.status["running"] = json!(label);
            self.active = true;
        }
        if let Some(row) = self.id.as_deref().and_then(|id| state.receipt(id)) {
            row["state"] = json!("running");
        }
    }

    pub(crate) fn run(mut self, work: impl FnOnce() -> HandlerResult) -> HandlerResult {
        if self.monitor.lock().stopped {
            return Err(HttpException::new(503, "Server stopping").into());
        }
        self.start();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(Raised::other("RuntimeError", "EOS operation failed")));
        self.succeeded = match &result {
            Ok(Reply::Response(r)) => r.status < 400,
            Ok(_) => true,
            Err(_) => false,
        };
        result
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        if !self.active && self.id.is_none() {
            return;
        }
        let mut state = self.monitor.lock();
        if self.active {
            state.status["running"] = Value::Null;
        }
        if let Some(row) = self.id.as_deref().and_then(|id| state.receipt(id)) {
            row["state"] = json!(if self.succeeded {
                "completed"
            } else {
                "failed"
            });
            row["finished_at"] = json!(timestamp());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accept(monitor: &Monitor, id: &str) -> Result<Operation, Raised> {
        let row = eos_http::eosroutes::ROUTES
            .iter()
            .find(|row| row.1 == "/v1/energy-management/run")
            .unwrap();
        let mut request = Request::default();
        request
            .headers
            .push((b"idempotency-key".to_vec(), id.as_bytes().to_vec()));
        monitor.begin(row, &request)
    }

    fn json_body(result: HandlerResult) -> Value {
        let Reply::Response(response) = result.unwrap() else {
            panic!("expected response")
        };
        serde_json::from_slice(&response.body).unwrap()
    }

    #[test]
    fn adapter_failures_keep_the_last_success_of_each_phase() {
        let m = Monitor::default();
        m.acquisition(0);
        let acquired = json_body(m.status(0));
        assert_eq!(acquired["mapping_errors"], 0);
        assert!(acquired["last_acquisition_at"].is_string());
        assert!(acquired["dispatch_errors"].is_null());

        m.publication(None, vec![], Some(0), || {});
        let delivered = json_body(m.status(0));
        assert_eq!(delivered["dispatch_errors"], 0);
        assert!(delivered["last_dispatch_at"].is_string());

        m.acquisition(2);
        m.publication(None, vec![], Some(1), || {});
        m.publication(None, vec![], None, || {});
        let failed = json_body(m.status(0));
        assert_eq!(failed["mapping_errors"], 2);
        assert_eq!(failed["dispatch_errors"], 1);
        assert_eq!(
            failed["last_acquisition_at"],
            acquired["last_acquisition_at"]
        );
        assert_eq!(failed["last_dispatch_at"], delivered["last_dispatch_at"]);
    }

    #[test]
    fn active_receipt_survives_eviction_and_retries() {
        let m = Monitor::default();
        let pending = accept(&m, "busy-001").unwrap();
        for i in 0..140 {
            let id = format!("request-{i}");
            accept(&m, &id)
                .unwrap()
                .run(|| reply(&Value::Null))
                .unwrap();
        }
        assert!(accept(&m, "busy-001").is_err());
        assert!(m.lookup("request-0").is_err());
        assert!(m.lookup("request-139").is_ok());
        assert!(accept(&m, "bad").is_err());
        drop(pending);
        assert_eq!(json_body(m.lookup("busy-001"))["state"], "failed");
    }

    #[test]
    fn rejected_work_cannot_clear_a_running_job() {
        let m = Monitor::default();
        let queued = accept(&m, "queued-1").unwrap();
        let accepted = accept(&m, "queued-0").unwrap();
        m.drain();
        assert!(accepted.run(|| reply(&Value::Null)).is_ok());
        assert_eq!(json_body(m.lookup("queued-0"))["state"], "completed");
        let scheduled = m.scheduled();
        m.stop();
        assert!(queued.run(|| reply(&Value::Null)).is_err());
        assert_eq!(json_body(m.lookup("queued-1"))["state"], "failed");
        assert_eq!(json_body(m.status(0))["running"], "scheduled");
        drop(scheduled);
        assert!(json_body(m.status(0))["running"].is_null());
        assert!(accept(&m, "queued-2").is_err());
    }

    #[test]
    fn explicit_error_response_finishes_as_failed() {
        let m = Monitor::default();
        accept(&m, "rejected-1")
            .unwrap()
            .run(|| {
                assert_eq!(json_body(m.lookup("rejected-1"))["state"], "running");
                Ok(Reply::Response(Response::new(422, vec![], None, &[])))
            })
            .unwrap();
        assert_eq!(json_body(m.lookup("rejected-1"))["state"], "failed");
    }
}
