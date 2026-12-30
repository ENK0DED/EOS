//! Single owner of the live EOS services.
//!
//! The configuration, measurement and prediction objects share thread-local
//! state, including SQLite connections. Keep them on one blocking thread.
//! The HTTP event loop holds a bounded queue and probes for published GETs.

use crate::home;
use crate::monitor::{Monitor, Operation};
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::thread;

use eos_http::app::{App, Handler, HandlerResult, Reply};
use eos_http::eosredirect::SettingsSource;
use eos_http::eosroutes::RouteRow;
use eos_http::log::LogSink;
use eos_http::problem::{HttpException, Raised};
use eos_http::request::Request;
use eos_http::{dashboard, docs, eosredirect, eosroutes};
use eos_pydantic::value::Value;
use tokio::sync::{Semaphore, mpsc, oneshot};

/// Answer without queuing a worker job.
pub type Probe = Arc<dyn Fn() -> HandlerResult + Send + Sync>;

/// The rest of a read that waits for another system and needs the live state no more.
pub type Outside = Box<dyn FnOnce() -> HandlerResult + Send>;

/// The stateful operations between the documentation and redirect routes.
pub trait Service {
    /// Give the HTTP event loop access to the timestamps of the running service.
    fn health(&self) -> Probe;
    /// Observations available while live state is busy.
    fn monitor(&self) -> Monitor {
        Monitor::default()
    }

    /// Additional operations that can be answered without borrowing live services. Those
    /// that change something get a receipt like the queued ones.
    /// The owner supplies these once, after initialization.
    fn probes(&self) -> Vec<(&'static str, Probe)> {
        Vec::new()
    }

    /// Take what a GET needs from the live state and return the rest of it, which then runs
    /// without the owner. `None` for operations that [`Service::handle`] answers.
    fn outside(&mut self, _row: &'static RouteRow) -> Option<Outside> {
        None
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

/// Work after an accepted request and before its answer. It ends the operation.
pub(crate) type Completion =
    Arc<dyn Fn(Operation) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// The operation that is answered only when its [`Completion`] has ended.
pub(crate) const RESTART: &str = "fastapi_admin_server_restart_post";

/// A handle to the shared service. Clones access the same owner.
pub struct Worker<S> {
    pub(crate) monitor: Monitor,
    queue: mpsc::Sender<Job<S>>,
    probes: Arc<[(&'static str, Probe)]>,
    pub(crate) restart: Arc<OnceLock<Completion>>,
}

impl<S> Clone for Worker<S> {
    fn clone(&self) -> Self {
        Self {
            monitor: self.monitor.clone(),
            queue: self.queue.clone(),
            probes: self.probes.clone(),
            restart: self.restart.clone(),
        }
    }
}

/// The requests that wait for another system at the same time. The others wait for their turn
/// and leave the threads for blocking work to the server.
const OUTSIDE_REQUESTS: usize = 4;

/// The reads of all entities at the same time. A slow answer keeps one far longer than the client
/// waits, so they have places of their own and never hold up the other requests.
const HOME_READS: usize = 2;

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
            restart: Arc::default(),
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
        self.submit(operation, false).await
    }

    /// [`Worker::call`] for an operation that is of no use without the caller: it is left out
    /// if the result is no longer awaited when its turn comes.
    pub(crate) async fn call_while_awaited<R: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut S) -> R + Send + 'static,
    ) -> Result<R, Raised> {
        self.submit(operation, true).await
    }

    async fn submit<R: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut S) -> R + Send + 'static,
        while_awaited: bool,
    ) -> Result<R, Raised> {
        let (answer, result) = oneshot::channel();
        self.queue
            .send(Box::new(move |state| {
                if while_awaited && answer.is_closed() {
                    return;
                }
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
        let outside_requests = Arc::new(Semaphore::new(OUTSIDE_REQUESTS));
        let home_reads = Arc::new(Semaphore::new(HOME_READS));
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
                .find(|(name, _)| *name == row.2)
                .map(|(_, probe)| probe.clone());
            let reads_home = row.1 == home::PATH;
            let outside_requests = if reads_home {
                home_reads.clone()
            } else {
                outside_requests.clone()
            };
            let handler = Handler::asynchronous(move |request| {
                let worker = worker.clone();
                let outside_requests = outside_requests.clone();
                let probe = probe.clone();
                async move {
                    if let Some(probe) = probe {
                        if worker.queue.is_closed() {
                            return Err(HttpException::new(503, "EOS service stopped").into());
                        }
                        if row.0 != "GET" {
                            let mut operation = worker.monitor.begin(row, &request)?;
                            let reply = operation.perform(|| probe());
                            if reply.is_ok()
                                && row.2 == RESTART
                                && let Some(completion) = worker.restart.get()
                            {
                                completion(operation).await;
                            }
                            return reply;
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
                    let permit = worker
                        .queue
                        .reserve()
                        .await
                        .map_err(|_| HttpException::new(503, "EOS service stopped"))?;
                    // No await between acceptance and send, even on disconnect.
                    let operation = worker.monitor.begin(row, &request)?;
                    let (tx, rx) = oneshot::channel();
                    permit.send(Box::new(move |state| {
                        if read && tx.is_closed() {
                            return;
                        }
                        let mut outside = None;
                        let result = operation.run(|| {
                            outside = if read { state.outside(row) } else { None };
                            if outside.is_some() {
                                return Ok(Reply::Content(Value::None));
                            }
                            state.handle(row, request)
                        });
                        let _ = tx.send((result, outside));
                    }));
                    let (result, outside) = rx
                        .await
                        .map_err(|_| HttpException::new(503, "EOS service stopped"))?;
                    match outside {
                        Some(work) => {
                            let answer = async move {
                                let permit = outside_requests
                                    .acquire_owned()
                                    .await
                                    .map_err(|_| HttpException::new(503, "EOS service stopped"))?;
                                // The work goes on without the client, so it keeps the permit.
                                let work = tokio::task::spawn_blocking(move || {
                                    let _permit = permit;
                                    work()
                                });
                                work.await.map_err(|_| {
                                    Raised::other("RuntimeError", "EOS operation failed")
                                })?
                            };
                            if reads_home {
                                home::within(home::LIMIT, answer).await
                            } else {
                                answer.await
                            }
                        }
                        None => result,
                    }
                }
            });
            let mut route = eosroutes::route(row, handler).map_err(io::Error::other)?;
            // Only compress data reads. In particular, keep settings, backups,
            // administrative operations and logs out of the compression path.
            route.compress_json = row.0 == "GET"
                && (row.1.starts_with("/v1/measurement/")
                    || row.1.starts_with("/v1/prediction/")
                    || row.1.starts_with("/v1/energy-management/")
                    || row.1 == "/v1/models");
            app.push(route);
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
