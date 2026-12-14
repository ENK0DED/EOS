//! Single owner of the live EOS services.
//!
//! The configuration, measurement and prediction objects share thread-local
//! state, including SQLite connections. Keep them on one blocking thread.
//! The HTTP event loop holds a bounded queue and probes for published GETs.

use crate::monitor::Monitor;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::thread;

use eos_http::app::{App, Handler, HandlerResult};
use eos_http::eosredirect::SettingsSource;
use eos_http::eosroutes::RouteRow;
use eos_http::log::LogSink;
use eos_http::problem::{HttpException, Raised};
use eos_http::request::Request;
use eos_http::{dashboard, docs, eosredirect, eosroutes};
use tokio::sync::{mpsc, oneshot};

/// Read a published response without queuing a worker job.
pub type Probe = Arc<dyn Fn() -> HandlerResult + Send + Sync>;

/// The stateful operations between the documentation and redirect routes.
pub trait Service {
    /// Give the HTTP event loop access to the timestamps of the running service.
    fn health(&self) -> Probe;
    /// Observations available while live state is busy.
    fn monitor(&self) -> Monitor {
        Monitor::default()
    }

    /// Additional GETs that can be answered without borrowing live services.
    /// The owner supplies these once, after initialization.
    fn probes(&self) -> Vec<(&'static str, Probe)> {
        Vec::new()
    }

    /// Dispatch an operation. The request has the path parameters of the
    /// matched row and the body of operations that read one.
    ///
    /// # Errors
    ///
    /// Handler errors are rendered by the application's EOS error handlers.
    fn handle(&mut self, row: &'static RouteRow, request: Request) -> HandlerResult;
}

type Job<S> = Box<dyn FnOnce(&mut S) + Send>;

/// A handle to the shared service. Clones access the same owner.
pub struct Worker<S> {
    pub(crate) monitor: Monitor,
    queue: mpsc::Sender<Job<S>>,
    probes: Arc<[(&'static str, Probe)]>,
}

impl<S> Clone for Worker<S> {
    fn clone(&self) -> Self {
        Self {
            monitor: self.monitor.clone(),
            queue: self.queue.clone(),
            probes: self.probes.clone(),
        }
    }
}

/// Limit retained request bodies while a slow operation is in progress.
const QUEUE_SIZE: usize = 8;

impl<S: Service + 'static> Worker<S> {
    /// Construct the service on its owning thread. Returns only once startup
    /// has succeeded. Dropping all the handles drains the queue and drops the
    /// service on the owner thread.
    ///
    /// # Errors
    ///
    /// Propagates initialization errors and failure to start the thread.
    pub async fn start(init: impl FnOnce() -> io::Result<S> + Send + 'static) -> io::Result<Self> {
        Self::start_inner(init, false).await
    }

    pub(crate) async fn start_inner(
        init: impl FnOnce() -> io::Result<S> + Send + 'static,
        offline: bool,
    ) -> io::Result<Self> {
        let (queue, mut receiver) = mpsc::channel::<Job<S>>(QUEUE_SIZE);
        let (ready, started) = oneshot::channel();
        thread::Builder::new()
            .name("wattwerk".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let mut service = match init() {
                    Ok(service) => service,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let mut probes = service.probes();
                probes.push(("fastapi_health_get", service.health()));
                if ready.send(Ok((probes, service.monitor()))).is_err() {
                    return;
                }
                let mut serve = || {
                    while let Some(job) = receiver.blocking_recv() {
                        job(&mut service);
                    }
                };
                if offline {
                    eos_emplan::emplan::ids::with_rest_uuids(serve);
                } else {
                    serve();
                }
            })?;
        let (probes, monitor) = started
            .await
            .map_err(|_| io::Error::other("EOS service initialization failed"))??;
        Ok(Self {
            queue,
            monitor,
            probes: probes.into(),
        })
    }

    /// Wait asynchronously for queue space. Once accepted, an operation runs
    /// to completion even if the caller disconnects.
    ///
    /// # Errors
    ///
    /// Returns 503 if the service has stopped, or 500 on a panic in the operation.
    pub async fn call<R: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut S) -> R + Send + 'static,
    ) -> Result<R, Raised> {
        let (answer, result) = oneshot::channel();
        self.queue
            .send(Box::new(move |state| {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(state)))
                        .map_err(|_| Raised::other("RuntimeError", "EOS operation failed"));
                let _ = answer.send(result);
            }))
            .await
            .map_err(|_| HttpException::new(503, "EOS service stopped"))?;
        result
            .await
            .map_err(|_| HttpException::new(503, "EOS service stopped"))?
    }
}

impl<S: Service + 'static> Worker<S> {
    /// Compose the public application. Test-control routes are excluded.
    ///
    /// # Errors
    ///
    /// Returns a route compilation error or failure to load the requested web build.
    pub fn app(
        &self,
        log: Arc<dyn LogSink>,
        settings: &SettingsSource,
        web: Option<&Path>,
    ) -> io::Result<App> {
        let mut app = App::new(log);
        for route in docs::routes().map_err(io::Error::other)? {
            app.push(route);
        }
        for row in eosroutes::ROUTES
            .iter()
            .chain(crate::runtime::NATIVE_ROUTES)
        {
            let worker = self.clone();
            let probe = self
                .probes
                .iter()
                .find(|(name, _)| row.0 == "GET" && *name == row.2)
                .map(|(_, probe)| probe.clone());
            let handler = Handler::asynchronous(move |request| {
                let worker = worker.clone();
                let probe = probe.clone();
                async move {
                    if let Some(probe) = probe {
                        if worker.queue.is_closed() {
                            return Err(HttpException::new(503, "EOS service stopped").into());
                        }
                        return probe();
                    }
                    match row.2 {
                        "runtime_status" => {
                            return worker.monitor.status(QUEUE_SIZE - worker.queue.capacity());
                        }
                        "operation_status" => {
                            return worker
                                .monitor
                                .lookup(request.path_param("id").unwrap_or_default());
                        }
                        _ => {}
                    }
                    let read = row.0 == "GET";
                    let id = (!read).then(|| request.header("idempotency-key")).flatten();
                    let permit = worker
                        .queue
                        .reserve()
                        .await
                        .map_err(|_| HttpException::new(503, "EOS service stopped"))?;
                    let monitor = worker.monitor.clone();
                    if monitor.draining() {
                        return Err(HttpException::new(503, "Server stopping").into());
                    }
                    // From here to send there is no await. A disconnected request
                    // cannot leave an accepted operation without a queued job.
                    if let Some(key) = &id {
                        monitor.reserve(key, row.2)?;
                    }
                    let (tx, rx) = oneshot::channel();
                    permit.send(Box::new(move |state| {
                        if read && tx.is_closed() {
                            return;
                        }
                        if let Some(key) = &id {
                            monitor.mark(key, "running");
                        }
                        let result = if monitor.draining() {
                            Err(HttpException::new(503, "Server stopping").into())
                        } else {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                state.handle(row, request)
                            }))
                            .unwrap_or_else(|_| {
                                Err(Raised::other("RuntimeError", "EOS operation failed"))
                            })
                        };
                        if let Some(key) = &id {
                            let success = match &result {
                                Ok(eos_http::app::Reply::Response(r)) => r.status < 400,
                                Ok(_) => true,
                                Err(_) => false,
                            };
                            monitor.mark(key, if success { "completed" } else { "failed" });
                        }
                        let _ = tx.send(result);
                    }));
                    rx.await
                        .map_err(|_| HttpException::new(503, "EOS service stopped"))?
                }
            });
            app.push(eosroutes::route(row, handler).map_err(io::Error::other)?);
        }
        if let Some(web) = web {
            for route in dashboard::routes(web)? {
                app.push(route);
            }
        }
        for route in eosredirect::routes(settings).map_err(io::Error::other)? {
            app.push(route);
        }
        Ok(app)
    }
}
