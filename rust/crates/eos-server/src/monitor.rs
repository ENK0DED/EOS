//! Read-only runtime observations. None of the live providers are borrowed by HTTP readers.
use eos_http::{
    app::{HandlerResult, Reply},
    problem::{EosProblem, Raised},
    response::Response,
    retention::RetentionManager,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, Weak},
};

#[derive(Default)]
struct State {
    status: Value,
    times: eos_ems::RunTimes,
    operations: VecDeque<Value>,
    scheduler: Weak<RetentionManager>,
    draining: bool,
    revision: u64,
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
    pub(crate) fn drain(&self) {
        self.lock().draining = true;
    }
    pub(crate) fn draining(&self) -> bool {
        self.lock().draining
    }
    pub(crate) fn publication(&self, publish: impl FnOnce()) {
        let mut state = self.lock();
        publish();
        state.revision += 1;
        state.status["revision"] = json!(state.revision);
    }
    pub(crate) fn saved(&self, ok: bool) {
        let mut state = self.lock();
        state.status["save_failed"] = json!(!ok);
        if ok {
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
        let row=state.operations.iter().find(|row|row["id"]==id).ok_or_else(||EosProblem::new(404,"Unknown operation","Check the current state before retrying. This process has no receipt for that ID."))?;
        reply(row)
    }
    pub(crate) fn reserve(&self, id: &str, name: &str) -> Result<(), Raised> {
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
        let mut state = self.lock();
        if state.operations.iter().any(|r| r["id"] == id) {
            return Err(EosProblem::new(
                409,
                "Operation already accepted",
                "Read GET /v1/operations/{id} before submitting new work.",
            )
            .into());
        }
        if state.operations.len() >= 128 {
            let i = state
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
            state.operations.remove(i);
        }
        state.operations.push_back(json!({"id":id,"operation":name,"state":"queued","accepted_at":timestamp(),"finished_at":null}));
        Ok(())
    }
    pub(crate) fn mark(&self, id: &str, phase: &str) {
        if let Some(row) = self.lock().operations.iter_mut().find(|r| r["id"] == id) {
            row["state"] = json!(phase);
            if phase != "running" {
                row["finished_at"] = json!(timestamp());
            }
        }
    }
}

#[test]
fn active_receipt_survives_eviction_and_retries() {
    let m = Monitor::default();
    m.reserve("busy-001", "run").unwrap();
    m.mark("busy-001", "running");
    for i in 0..140 {
        let id = format!("request-{i}");
        m.reserve(&id, "run").unwrap();
        m.mark(&id, "completed");
    }
    assert!(m.reserve("busy-001", "run").is_err());
    assert!(m.lookup("request-0").is_err());
    assert!(m.lookup("request-139").is_ok());
    assert!(m.reserve("bad", "run").is_err());
}
