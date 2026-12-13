//! Serve the built Wattwerk application alongside the EOS API.
//!
//! The router uses hash navigation and Vite emits relative asset URLs. An ingress
//! proxy can therefore strip its prefix without the server knowing the public URL.
//! Only known bundle files become routes. No request path is used for file I/O.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;

use crate::app::{App, Handler, Reply, Route};
use crate::response::Response;

const MAX_FILES: usize = 512;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_BUNDLE: u64 = 32 * 1024 * 1024;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn load(path: &Path, remaining: &mut u64) -> io::Result<Arc<[u8]>> {
    if !path.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular Wattwerk bundle file"));
    }
    let limit = MAX_FILE.min(*remaining);
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return Err(invalid("empty or oversized Wattwerk bundle file"));
    }
    *remaining -= bytes.len() as u64;
    Ok(bytes.into())
}

fn file_route(
    path: &str,
    bytes: Arc<[u8]>,
    media: &'static str,
    cache: &'static str,
) -> io::Result<Route> {
    App::starlette_route(
        &["GET", "HEAD"],
        path,
        "wattwerk",
        Handler::asynchronous(move |_| {
            let bytes = Arc::clone(&bytes);
            async move {
                Ok(Reply::Response(Response::new(
                    200,
                    bytes.to_vec(),
                    Some(media),
                    &[("cache-control", cache)],
                )))
            }
        }),
    )
    .map_err(io::Error::other)
}

/// Load a Vite production directory at startup. Register after the API routes
/// and before the fallback redirects. Omit these routes for API-only operation.
///
/// # Errors
///
/// Returns an error for an unreadable or incomplete build, a non-regular file,
/// an unexpected asset format or a bundle exceeding the startup limits.
pub fn routes(root: &Path) -> io::Result<Vec<Route>> {
    let mut remaining = MAX_BUNDLE;
    let index = load(&root.join("index.html"), &mut remaining)?;
    let mut routes = vec![
        file_route("/", Arc::clone(&index), "text/html", "no-cache")?,
        file_route("/index.html", index, "text/html", "no-cache")?,
    ];
    let assets = root.join("assets");
    if !assets.symlink_metadata()?.is_dir() {
        return Err(invalid("expected a Wattwerk assets directory"));
    }
    let mut scripts = false;
    for (count, entry) in fs::read_dir(assets)?.enumerate() {
        if count >= MAX_FILES {
            return Err(invalid("too many Wattwerk assets"));
        }
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_str().ok_or_else(|| invalid("invalid asset name"))?;
        if name.starts_with('.')
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(invalid("invalid Wattwerk asset name"));
        }
        let media = match name.rsplit_once('.') {
            Some((_, "js")) => {
                scripts = true;
                "text/javascript"
            }
            Some((_, "css")) => "text/css",
            Some((_, "woff2")) => "font/woff2",
            _ => return Err(invalid("unexpected Wattwerk asset type")),
        };
        routes.push(file_route(
            &format!("/assets/{name}"),
            load(&entry.path(), &mut remaining)?,
            media,
            "public, max-age=31536000, immutable",
        )?);
    }
    if !scripts {
        return Err(invalid("missing Wattwerk JavaScript bundle"));
    }
    Ok(routes)
}
