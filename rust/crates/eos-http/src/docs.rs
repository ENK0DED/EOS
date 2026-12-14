//! The native OpenAPI schema and the three fixed documentation pages.
//! `python -m parity.rest.wattwerk` adds native operations and storage options
//! to the upstream schema. The REST replay checks the generated document.

use crate::app::{App, Handler, Reply, Route};
use crate::response::Response;
use crate::router::RouteError;

/// The OpenAPI document (`app.openapi()`), as `JSONResponse` writes it.
pub const OPENAPI_JSON: &[u8] = include_bytes!("../data/openapi.json");
/// `get_swagger_ui_html(...)` of `/docs`.
pub const DOCS_HTML: &[u8] = include_bytes!("../data/docs.html");
/// `get_swagger_ui_oauth2_redirect_html()` of `/docs/oauth2-redirect`.
pub const OAUTH2_REDIRECT_HTML: &[u8] = include_bytes!("../data/oauth2-redirect.html");
/// `get_redoc_html(...)` of `/redoc`.
pub const REDOC_HTML: &[u8] = include_bytes!("../data/redoc.html");

/// A Starlette route for `GET` and `HEAD` that answers fixed bytes.
fn fixed(
    path: &str,
    name: &str,
    body: &'static [u8],
    media_type: &'static str,
) -> Result<Route, RouteError> {
    App::starlette_route(
        &["GET", "HEAD"],
        path,
        name,
        Handler::asynchronous(move |_request| async move {
            Ok(Reply::Response(Response::new(
                200,
                body.to_vec(),
                Some(media_type),
                &[],
            )))
        }),
    )
}

/// The four documentation routes in their order.
///
/// # Errors
///
/// None in practice: the paths are fixed and valid.
pub fn routes() -> Result<Vec<Route>, RouteError> {
    Ok(vec![
        fixed("/openapi.json", "openapi", OPENAPI_JSON, "application/json")?,
        fixed("/docs", "swagger_ui_html", DOCS_HTML, "text/html")?,
        fixed(
            "/docs/oauth2-redirect",
            "swagger_ui_redirect",
            OAUTH2_REDIRECT_HTML,
            "text/html",
        )?,
        fixed("/redoc", "redoc_html", REDOC_HTML, "text/html")?,
    ])
}
