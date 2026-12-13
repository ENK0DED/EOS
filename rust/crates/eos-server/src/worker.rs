//! Single owner of the live EOS services.
//!
//! The configuration, measurement and prediction objects share thread-local
//! state, including SQLite connections. Keep them on one blocking thread.
//! The HTTP event loop owns only a bounded queue and stays responsive while
//! an update waits for a provider or the planner runs.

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

/// The stateful operations between the documentation and redirect routes.
pub trait Service {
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
    queue: mpsc::Sender<Job<S>>,
}

impl<S> Clone for Worker<S> {
    fn clone(&self) -> Self {
        Self {
            queue: self.queue.clone(),
        }
    }
}

/// Limit retained request bodies while a slow operation is in progress.
const QUEUE_SIZE: usize = 8;

impl<S: 'static> Worker<S> {
    /// Construct the service on its owning thread. Returns only once startup
    /// has succeeded. Dropping all the handles drains the queue and drops the
    /// service on the owner thread.
    ///
    /// # Errors
    ///
    /// Propagates initialization errors and failure to start the thread.
    pub async fn start(init: impl FnOnce() -> io::Result<S> + Send + 'static) -> io::Result<Self> {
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
                if ready.send(Ok(())).is_err() {
                    return;
                }
                while let Some(job) = receiver.blocking_recv() {
                    job(&mut service);
                }
            })?;
        started
            .await
            .map_err(|_| io::Error::other("EOS service initialization failed"))??;
        Ok(Self { queue })
    }

    /// Enqueue one operation without holding up other connections. Skip work
    /// cancelled before dispatch. Once begun, a mutation always runs to completion.
    ///
    /// # Errors
    ///
    /// Returns 503 when all queue slots are occupied or the service has stopped.
    pub async fn call<R: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut S) -> R + Send + 'static,
    ) -> Result<R, Raised> {
        let (answer, result) = oneshot::channel();
        self.queue
            .try_send(Box::new(move |state| {
                if !answer.is_closed() {
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| operation(state)))
                            .map_err(|_| Raised::other("RuntimeError", "EOS operation failed"));
                    let _ = answer.send(result);
                }
            }))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => {
                    HttpException::new(503, "EOS service is busy")
                }
                mpsc::error::TrySendError::Closed(_) => {
                    HttpException::new(503, "EOS service stopped")
                }
            })?;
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
        for row in eosroutes::ROUTES {
            let worker = self.clone();
            let handler = Handler::asynchronous(move |request| {
                let worker = worker.clone();
                async move { worker.call(move |state| state.handle(row, request)).await? }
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
