//! The routes at the end of `akkudoktoreos/server/eos.py`: `/site-map` and the catch-all
//! routes `/{path:path}` for `DELETE`, `GET`, `POST` and `PUT`, which answer every path
//! no other route takes: a redirect to EOSdash or to the documentation, or an error page.
//!
//! The functions are `redirect`, `_sanitize_redirect_path`, `_trusted_request_hosts`,
//! `_eosdash_base_url` and `_eosdash_unknown_page`, with the server settings they read
//! as [`ServerSettings`] (the application crate takes them from the configuration on
//! every request, as the reference does).

use std::sync::Arc;

use crate::app::{App, Handler, Reply, Route};
use crate::problem::create_error_page;
use crate::pyurl;
use crate::request::Request;
use crate::response::Response;
use crate::router::RouteError;

/// The settings of `config.server` the redirect reads, and `get_host_ip()`.
#[derive(Clone)]
pub struct ServerSettings {
    /// `server.host`.
    pub host: Option<String>,
    /// `server.eosdash_host`.
    pub eosdash_host: Option<String>,
    /// `server.eosdash_port`.
    pub eosdash_port: Option<i64>,
    /// `server.eosdash_public_url`.
    pub eosdash_public_url: Option<String>,
    /// `server.get_host_ip()`: the address of the host (called on every request).
    pub host_ip: Arc<dyn Fn() -> String + Send + Sync>,
}

impl std::fmt::Debug for ServerSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerSettings")
            .field("host", &self.host)
            .field("eosdash_host", &self.eosdash_host)
            .field("eosdash_port", &self.eosdash_port)
            .field("eosdash_public_url", &self.eosdash_public_url)
            .finish_non_exhaustive()
    }
}

impl ServerSettings {
    /// The settings after `setup_eos_config` with the defaults: host `127.0.0.1`, port
    /// 8503, `eosdash_host` the host, `eosdash_port` the port plus one, no public URL.
    pub fn defaults(host_ip: Arc<dyn Fn() -> String + Send + Sync>) -> Self {
        Self {
            host: Some("127.0.0.1".to_owned()),
            eosdash_host: Some("127.0.0.1".to_owned()),
            eosdash_port: Some(8504),
            eosdash_public_url: None,
            host_ip,
        }
    }
}

/// `server.get_host_ip()`: the local address of a UDP socket connected to `8.8.8.8:80`
/// (nothing is sent), `127.0.0.1` if that fails.
pub fn get_host_ip() -> String {
    let probe = || -> std::io::Result<String> {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.connect("8.8.8.8:80")?;
        Ok(socket.local_addr()?.ip().to_string())
    };
    probe().unwrap_or_else(|_| "127.0.0.1".to_owned())
}

/// `str(value)` of an optional setting: `"None"` for `None`.
fn py_str(value: Option<&String>) -> String {
    value.cloned().unwrap_or_else(|| "None".to_owned())
}

/// `_sanitize_redirect_path(path)`: a relative path without scheme, host or `..` above
/// the root, or `None`.
pub fn sanitize_redirect_path(path: &str) -> Option<String> {
    let cleaned = path.replace('\\', "/");
    let cleaned = cleaned.trim_start_matches([' ', '/']);
    let lowered = eos_time::pystr::lower(cleaned);
    if lowered.starts_with("http://")
        || lowered.starts_with("https://")
        || lowered.starts_with("//")
        || lowered.contains("://")
    {
        return None;
    }
    let segments: Vec<&str> = cleaned
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    let mut parts: Vec<&str> = Vec::new();
    for segment in &segments {
        if *segment == ".." {
            parts.pop()?;
        } else {
            parts.push(segment);
        }
    }
    let mut safe_path = parts.join("/");
    if !safe_path.is_empty() && segments.last() == Some(&"..") {
        safe_path.push('/');
    }
    // `urlsplit(safe_path)`: a scheme in the first segment is refused. It raises only for
    // a netloc, which needs `//` after the scheme: refused above as `://`.
    match pyurl::urlsplit(&safe_path) {
        Ok(parsed) if parsed.scheme.is_empty() && parsed.netloc.is_empty() => Some(safe_path),
        Ok(_) | Err(_) => None,
    }
}

/// `_trusted_request_hosts()`.
fn trusted_request_hosts(settings: &ServerSettings) -> Vec<String> {
    let mut hosts = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "::1".to_owned(),
    ];
    for host in [&settings.host, &settings.eosdash_host]
        .into_iter()
        .flatten()
    {
        if !host.is_empty() && host != "0.0.0.0" && host != "::" {
            hosts.push(eos_time::pystr::lower(host));
        }
    }
    hosts.push((settings.host_ip)());
    hosts
}

/// `_eosdash_base_url(request)`: the base URL of EOSdash without the trailing slash, or
/// `None` for a request host that is not trusted.
pub fn eosdash_base_url(request: &Request, settings: &ServerSettings) -> Option<String> {
    if let Some(public) = settings
        .eosdash_public_url
        .as_ref()
        .filter(|url| !url.is_empty())
    {
        return Some(public.trim_end_matches('/').to_owned());
    }
    let port = settings
        .eosdash_port
        .filter(|port| *port != 0)
        .unwrap_or(8504);
    let scheme = if request.url_parts().scheme == "https" {
        "https"
    } else {
        "http"
    };
    let mut host = request.url_parts().hostname().unwrap_or_default();
    if host.is_empty() || host == "0.0.0.0" || host == "::" {
        host = match settings
            .eosdash_host
            .as_ref()
            .filter(|host| !host.is_empty())
        {
            Some(eosdash_host) => eosdash_host.clone(),
            None => py_str(settings.host.as_ref()),
        };
        if host == "0.0.0.0" || host == "::" {
            host = (settings.host_ip)();
        }
    }
    let requested = eos_time::pystr::lower(&host);
    let mut trusted = trusted_request_hosts(settings)
        .into_iter()
        .find(|trusted| *trusted == requested)?;
    if trusted.contains(':') {
        trusted = format!("[{trusted}]");
    }
    Some(format!("{scheme}://{trusted}:{port}"))
}

/// `_eosdash_unknown_page(request, status_code)`.
fn eosdash_unknown_page(request: &Request, status: u16) -> Response {
    let url = request.url();
    let netloc = request.url_parts().netloc;
    let page = create_error_page(
        &status.to_string(),
        "EOSdash Address Unknown",
        &format!(
            "URL is unknown: '{url}'. EOSdash can not be addressed for host '{netloc}'. Set 'server.eosdash_public_url' to the public address of EOSdash."
        ),
        "Untrusted request host",
        None,
        "Open link",
    );
    Response::html(status, &page)
}

/// `redirect(request, path)`.
pub fn redirect(request: &Request, path: &str, settings: &ServerSettings) -> Response {
    let base_url = eosdash_base_url(request, settings);
    if !(path.starts_with("eosdash") || path.is_empty()) {
        let Some(base_url) = base_url else {
            return eosdash_unknown_page(request, 404);
        };
        let page = create_error_page(
            "404",
            "Page Not Found",
            &format!(
                "URL is unknown: '{}'. Did you want to connect to EOSdash?",
                request.url()
            ),
            "Unknown URL",
            Some(&format!("{base_url}/")),
            "Open EOSdash",
        );
        return Response::html(404, &page);
    }
    if settings.eosdash_port.is_some_and(|port| port != 0) {
        let Some(base_url) = base_url else {
            return eosdash_unknown_page(request, 404);
        };
        let Some(safe_path) = sanitize_redirect_path(path) else {
            return eosdash_unknown_page(request, 404);
        };
        let url = format!("{base_url}/{}", pyurl::quote(&safe_path, "/"));
        return Response::redirect(&url, 303);
    }
    Response::redirect("/docs", 303)
}

/// The settings a route reads on every request.
pub type SettingsSource = Arc<dyn Fn() -> ServerSettings + Send + Sync>;

/// `/site-map` (`def site_map`, sync) and the four catch-all routes (`async def`), in the
/// order of `eos.py`.
///
/// # Errors
///
/// None in practice: the paths are fixed and valid.
pub fn routes(settings: &SettingsSource) -> Result<Vec<Route>, RouteError> {
    let mut routes = vec![
        App::api_route(
            "GET",
            "/site-map",
            "site_map",
            Handler::synchronous(|_request| Ok(Reply::Response(Response::redirect("/docs", 307)))),
        )?
        .hidden(),
    ];
    for (method, name) in [
        ("DELETE", "redirect_delete"),
        ("GET", "redirect_get"),
        ("POST", "redirect_post"),
        ("PUT", "redirect_put"),
    ] {
        let settings = Arc::clone(settings);
        let handler = Handler::asynchronous(move |request: Request| {
            let settings = settings();
            async move {
                let path = request.path_param("path").unwrap_or_default().to_owned();
                Ok(Reply::Response(redirect(&request, &path, &settings)))
            }
        });
        routes.push(App::api_route(method, "/{path:path}", name, handler)?.hidden());
    }
    Ok(routes)
}

#[cfg(test)]
mod tests {
    use super::sanitize_redirect_path;

    #[test]
    fn sanitize_matches_the_reference() {
        // `_sanitize_redirect_path(path)` of the reference.
        let cases: [(&str, Option<&str>); 12] = [
            ("eosdash", Some("eosdash")),
            ("eosdash/", Some("eosdash")),
            ("eosdash/../../secret", None),
            ("eosdash/a/..", Some("eosdash/")),
            ("eosdash/./a//b", Some("eosdash/a/b")),
            ("eosdash//evil.example/x", Some("eosdash/evil.example/x")),
            ("eosdashhttp://x", None),
            ("eosdash\\..\\x", Some("x")),
            ("  /eosdash", Some("eosdash")),
            ("", Some("")),
            ("eosdash:x", None),
            ("eosdash/a:b", Some("eosdash/a:b")),
        ];
        for (path, expected) in cases {
            assert_eq!(
                sanitize_redirect_path(path).as_deref(),
                expected,
                "{path:?}"
            );
        }
    }
}
