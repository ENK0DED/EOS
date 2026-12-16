//! The application: FastAPI's routes with their handlers, dispatched as FastAPI 0.162 on
//! Starlette 1.7 does for `akkudoktoreos.server.eos:app`.
//!
//! A handler package declares an operation with [`App::route`] and writes the body of the
//! handler. A handler gets the [`Request`] (path parameters, query, headers, the body of
//! an operation with a body parameter) and returns a [`Reply`] or raises a [`Raised`].
//! The application routes, runs the handler where FastAPI runs it (an `async def` on the
//! event loop, a `def` in the thread pool), serializes the reply as the route declares
//! and answers a raised exception with the handler registered for its class
//! (`problem::handle`). A panic of a handler (also of its closure before the future
//! exists) or of a default factory is an exception like any other: the 500
//! problem document and a log line, the process goes on.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{PyErrorValue, Value};

use crate::log::{LogSink, StderrLog};
use crate::params::Signature;
use crate::problem::{self, Raised, StarletteHttpException};
use crate::request::Request;
use crate::response::Response;
use crate::router::{self, RouteError, RouteKind, RouteShape, Routed};
use crate::{compression, encode};

/// What a handler returns.
#[derive(Clone, Debug)]
pub enum Reply {
    /// A `Response` object: sent as it is (FastAPI does not serialize it).
    Response(Response),
    /// Any other value: serialized by the route's response model or
    /// `jsonable_encoder` (`encode`).
    Content(Value),
}

/// The result of a handler.
pub type HandlerResult = Result<Reply, Raised>;

/// The future of an `async` handler.
pub type HandlerFuture = Pin<Box<dyn Future<Output = HandlerResult> + Send + 'static>>;

/// The body of an operation.
#[derive(Clone)]
pub enum Handler {
    /// `async def`: runs on the event loop, one at a time with the other tasks of the loop.
    Async(Arc<dyn Fn(Request) -> HandlerFuture + Send + Sync>),
    /// `def`: runs in the thread pool (`run_in_threadpool`).
    Sync(Arc<dyn Fn(Request) -> HandlerResult + Send + Sync>),
}

impl std::fmt::Debug for Handler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Async(_) => "Handler::Async",
            Self::Sync(_) => "Handler::Sync",
        })
    }
}

impl Handler {
    /// An `async def` handler.
    pub fn asynchronous<F, Fut>(handler: F) -> Self
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = HandlerResult> + Send + 'static,
    {
        Self::Async(Arc::new(move |request| Box::pin(handler(request))))
    }

    /// A `def` handler.
    pub fn synchronous<F>(handler: F) -> Self
    where
        F: Fn(Request) -> HandlerResult + Send + Sync + 'static,
    {
        Self::Sync(Arc::new(handler))
    }
}

/// How a route serializes [`Reply::Content`] (FastAPI's `serialize_response`).
#[derive(Clone, Default)]
pub enum ResponseModel {
    /// No response model: `jsonable_encoder(content)`, then `JSONResponse` (Python's
    /// `json.dumps`, floats as `repr`, a non-finite float raises).
    #[default]
    None,
    /// A response model: `TypeAdapter.validate_python(content)`, then
    /// `TypeAdapter.dump_json(by_alias=True)` (pydantic's JSON, floats as pydantic writes
    /// them), sent as `application/json`. The annotation is kept with its adapter.
    Model(Arc<TypeAdapter>, Arc<Type>),
}

impl std::fmt::Debug for ResponseModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::None => "ResponseModel::None",
            Self::Model(..) => "ResponseModel::Model",
        })
    }
}

/// One route of the application.
#[derive(Clone, Debug)]
pub struct Route {
    /// Path, methods and kind.
    pub shape: RouteShape,
    /// The name of the endpoint (`route.name`).
    pub name: String,
    /// `include_in_schema`.
    pub include_in_schema: bool,
    /// The operation has a body parameter: FastAPI reads the body (and uvicorn sends
    /// `100 Continue` first if the client asked for it).
    pub reads_body: bool,
    /// Opt in to negotiated compression of large, non-secret JSON responses.
    pub compress_json: bool,
    /// The serialization of the reply.
    pub response_model: ResponseModel,
    /// The parameters FastAPI validates before the handler runs, if declared.
    pub signature: Option<Arc<Signature>>,
    /// The handler.
    pub handler: Handler,
}

impl Route {
    /// The route reads the body (an operation with a body parameter).
    pub fn with_body(mut self) -> Self {
        self.reads_body = true;
        self
    }

    /// The route validates `signature` before its handler runs; it reads the body if the
    /// signature has a body parameter.
    pub fn with_signature(mut self, signature: Signature) -> Self {
        self.reads_body = signature.body.is_some();
        self.signature = Some(Arc::new(signature));
        self
    }

    /// The route serializes its content with the response model `annotation`
    /// (`response_model=` or the return annotation of the Python handler).
    ///
    /// # Errors
    ///
    /// The exception pydantic raises for an annotation it refuses.
    pub fn with_model(mut self, annotation: &Type) -> Result<Self, PyErrorValue> {
        let adapter = TypeAdapter::try_new(annotation)?;
        self.response_model = ResponseModel::Model(Arc::new(adapter), Arc::new(annotation.clone()));
        Ok(self)
    }

    /// `include_in_schema=False`.
    pub fn hidden(mut self) -> Self {
        self.include_in_schema = false;
        self
    }
}

/// The application.
pub struct App {
    routes: Vec<Route>,
    /// `Router.redirect_slashes` (`True`).
    pub redirect_slashes: bool,
    /// Where the log lines go.
    pub log: Arc<dyn LogSink>,
}

impl std::fmt::Debug for App {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("App")
            .field("routes", &self.routes)
            .field("redirect_slashes", &self.redirect_slashes)
            .finish_non_exhaustive()
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new(Arc::new(StderrLog))
    }
}

impl App {
    /// An application without routes.
    pub fn new(log: Arc<dyn LogSink>) -> Self {
        Self {
            routes: Vec::new(),
            redirect_slashes: true,
            log,
        }
    }

    /// An `APIRoute` for one method (`@app.get(path)` and the others): appended after the
    /// routes added so far. Chain [`Route::with_body`], [`Route::with_model`] and
    /// [`Route::hidden`] on the result with [`App::push`].
    ///
    /// # Errors
    ///
    /// A path `compile_path` refuses.
    pub fn api_route(
        method: &str,
        path: &str,
        name: &str,
        handler: Handler,
    ) -> Result<Route, RouteError> {
        Ok(Route {
            shape: RouteShape::new(path, &[method], RouteKind::Api)?,
            name: name.to_owned(),
            include_in_schema: true,
            reads_body: false,
            compress_json: false,
            response_model: ResponseModel::None,
            signature: None,
            handler,
        })
    }

    /// A Starlette `Route` (`app.add_route(path, endpoint, methods)`): with `GET`, its
    /// methods hold `HEAD` too, in the order of their Python set.
    ///
    /// # Errors
    ///
    /// A path `compile_path` refuses; `GET` without `HEAD`.
    pub fn starlette_route(
        methods: &[&str],
        path: &str,
        name: &str,
        handler: Handler,
    ) -> Result<Route, RouteError> {
        Ok(Route {
            shape: RouteShape::new(path, methods, RouteKind::Starlette)?,
            name: name.to_owned(),
            include_in_schema: false,
            reads_body: false,
            compress_json: false,
            response_model: ResponseModel::None,
            signature: None,
            handler,
        })
    }

    /// Append a route.
    pub fn push(&mut self, route: Route) -> &mut Self {
        self.routes.push(route);
        self
    }

    /// Declare and append an `APIRoute` without body and response model.
    ///
    /// # Errors
    ///
    /// A path `compile_path` refuses.
    pub fn route(
        &mut self,
        method: &str,
        path: &str,
        name: &str,
        handler: Handler,
    ) -> Result<&mut Self, RouteError> {
        let route = Self::api_route(method, path, name, handler)?;
        Ok(self.push(route))
    }

    /// Put routes in front of all others (`app.router.routes[0:0] = routes`).
    pub fn insert_front(&mut self, routes: Vec<Route>) {
        self.routes.splice(0..0, routes);
    }

    /// The routes in their order.
    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    /// Route a request.
    pub fn resolve(&self, request: &Request) -> Routed {
        let shapes: Vec<&RouteShape> = self.routes.iter().map(|route| &route.shape).collect();
        router::route(&shapes, request, self.redirect_slashes)
    }

    /// Whether the routed request reads its body.
    pub fn reads_body(&self, routed: &Routed) -> bool {
        match routed {
            Routed::Route(index, _) => self
                .routes
                .get(*index)
                .is_some_and(|route| route.reads_body),
            _ => false,
        }
    }

    /// Route and answer a request (its body read if the route reads it).
    pub async fn handle(&self, request: Request) -> Response {
        let routed = self.resolve(&request);
        self.answer(routed, request).await
    }

    /// Answer a routed request.
    pub async fn answer(&self, routed: Routed, mut request: Request) -> Response {
        match routed {
            Routed::Route(index, params) => {
                request.path_params = params;
                let Some(route) = self.routes.get(index) else {
                    return self.raised(&StarletteHttpException::new(404).into(), &request);
                };
                if let Some(signature) = &route.signature {
                    match contained(|| signature.solve(&request)) {
                        Ok(arguments) => request.arguments = arguments,
                        Err(raised) => return self.raised(&raised, &request),
                    }
                }
                // Keep the scope for a possible problem response. The handler owns
                // the body and validated arguments, which can both be large.
                let body = std::mem::take(&mut request.body);
                let arguments = std::mem::take(&mut request.arguments);
                let handler_request = Request {
                    body,
                    arguments,
                    ..request.clone()
                };
                let outcome = run_handler(&route.handler, handler_request).await;
                let rendered = match outcome {
                    Ok(reply) => encode::render_reply(
                        reply,
                        &route.response_model,
                        &format!("{} {}", request.method, route.shape.path),
                    ),
                    Err(raised) => Err(raised),
                };
                match rendered {
                    Ok(response) if route.compress_json => compression::json(&request, response)
                        .await
                        .unwrap_or_else(|error| self.raised(&join_error(error), &request)),
                    Ok(response) => response,
                    Err(raised) => self.raised(&raised, &request),
                }
            }
            Routed::MethodNotAllowed(index) => {
                let allow = self
                    .routes
                    .get(index)
                    .map(|route| route.shape.allow())
                    .unwrap_or_default();
                let mut error = StarletteHttpException::new(405);
                error.headers.push(("Allow".to_owned(), allow));
                self.raised(&error.into(), &request)
            }
            Routed::Redirect(url) => Response::redirect(&url, 307),
            Routed::NotFound => self.raised(&StarletteHttpException::new(404).into(), &request),
        }
    }

    /// The answer of the handler registered for the class of `raised`.
    pub fn raised(&self, raised: &Raised, request: &Request) -> Response {
        problem::handle(raised, request, self.log.as_ref())
    }
}

/// The text of a panic payload.
pub(crate) fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "a handler panicked".to_owned()
    }
}

/// Run a handler where FastAPI runs it, with a panic turned into an exception.
pub async fn run_handler(handler: &Handler, request: Request) -> HandlerResult {
    match handler {
        Handler::Async(function) => {
            // The closure is called inside the task: code before its future exists
            // panics there as well.
            let function = Arc::clone(function);
            match tokio::spawn(async move { function(request).await }).await {
                Ok(result) => result,
                Err(error) => Err(join_error(error)),
            }
        }
        Handler::Sync(function) => {
            let function = Arc::clone(function);
            match tokio::task::spawn_blocking(move || function(request)).await {
                Ok(result) => result,
                Err(error) => Err(join_error(error)),
            }
        }
    }
}

/// Run `step`, a panic of it turned into the exception `PanicException` (the parameters
/// and their default factories are solved on the connection's task).
fn contained<T>(step: impl FnOnce() -> Result<T, Raised>) -> Result<T, Raised> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(step)).unwrap_or_else(|payload| {
        Err(Raised::other(
            "PanicException",
            &panic_text(payload.as_ref()),
        ))
    })
}

/// The exception of a task that panicked or was cancelled.
fn join_error(error: tokio::task::JoinError) -> Raised {
    let message = if error.is_panic() {
        panic_text(error.into_panic().as_ref())
    } else {
        "the handler was cancelled".to_owned()
    };
    Raised::other("PanicException", &message)
}
