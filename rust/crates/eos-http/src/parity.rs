//! The test-only control routes of the REST cases (`parity/rest/harness.py`,
//! `_add_control`), offered with `EOS_PARITY_CONTROL=1` in front of every other route:
//! `PUT /__parity/clock` (`async`, body `dict[str, str]`) and `POST /__parity/step`
//! (`async`, no body).

use std::sync::Arc;

use crate::app::{App, Route};
use crate::docs;
use crate::eosredirect::{self, SettingsSource};
use crate::eosroutes::{self, Kind, stub_handler};
use crate::log::LogSink;
use crate::router::RouteError;

/// The application of the parity binary: the documentation routes, the operations of
/// the reference as stubs, `/site-map` and the catch-all routes, and the control routes
/// in front of all with `control`.
///
/// # Errors
///
/// None in practice: every path is fixed and valid.
pub fn stub_app(
    settings: &SettingsSource,
    control: bool,
    log: Arc<dyn LogSink>,
) -> Result<App, RouteError> {
    let mut app = App::new(log);
    for route in docs::routes()?
        .into_iter()
        .chain(eosroutes::stub_routes()?)
        .chain(eosredirect::routes(settings)?)
    {
        app.push(route);
    }
    if control {
        app.insert_front(control_routes()?);
    }
    Ok(app)
}

/// The control routes in their order.
///
/// # Errors
///
/// None in practice: the paths are fixed and valid.
pub fn control_routes() -> Result<Vec<Route>, RouteError> {
    Ok(vec![
        App::api_route(
            "PUT",
            "/__parity/clock",
            "clock",
            stub_handler(Kind::Async, "clock"),
        )?
        .with_body()
        .hidden(),
        App::api_route(
            "POST",
            "/__parity/step",
            "step",
            stub_handler(Kind::Async, "step"),
        )?
        .hidden(),
    ])
}
