//! Serve the built Wattwerk application alongside the EOS API.
//!
//! The router uses hash navigation and Vite emits relative asset URLs. An ingress
//! proxy can therefore strip its prefix without the server knowing the public URL.
//! Only known bundle files become routes. No request path is used for file I/O.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;

use crate::app::{App, Handler, Reply, Route};
use crate::compression::{Coding, Preferences, not_acceptable};
use crate::response::Response;

const MAX_FILES: usize = 512;
const MAX_FILE: u64 = 8 * 1024 * 1024;
const MAX_BUNDLE: u64 = 32 * 1024 * 1024;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn load(path: &Path, remaining: &mut u64) -> io::Result<Vec<u8>> {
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
    Ok(bytes)
}

// Only the original URL is routable. All representations share its media
// type and cache lifetime, and count towards the same startup memory limit.
type Variants = BTreeMap<Coding, Vec<u8>>;

fn file_route(
    path: &str,
    variants: Arc<Variants>,
    media: &'static str,
    cache: &'static str,
) -> io::Result<Route> {
    App::starlette_route(
        &["GET", "HEAD"],
        path,
        "wattwerk",
        Handler::asynchronous(move |request| {
            let variants = Arc::clone(&variants);
            async move {
                let Some(coding) = Preferences::read(&request).best(variants.keys().copied())
                else {
                    return Ok(Reply::Response(not_acceptable()));
                };
                let mut headers = vec![("cache-control", cache), ("vary", "Accept-Encoding")];
                if coding != Coding::Identity {
                    headers.push(("content-encoding", coding.name()));
                }
                Ok(Reply::Response(Response::new(
                    200,
                    variants[&coding].clone(),
                    Some(media),
                    &headers,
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
    let mut index = Variants::new();
    index.insert(
        Coding::Identity,
        load(&root.join("index.html"), &mut remaining)?,
    );
    for (name, coding) in [
        ("index.html.br", Coding::Brotli),
        ("index.html.gz", Coding::Gzip),
    ] {
        let path = root.join(name);
        match path.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
            Ok(_) => index.insert(coding, load(&path, &mut remaining)?),
        };
    }
    let index = Arc::new(index);
    let mut routes = vec![
        file_route("/", Arc::clone(&index), "text/html", "no-cache")?,
        file_route("/index.html", index, "text/html", "no-cache")?,
    ];
    let assets = root.join("assets");
    if !assets.symlink_metadata()?.is_dir() {
        return Err(invalid("expected a Wattwerk assets directory"));
    }
    let mut files = BTreeMap::<String, Variants>::new();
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
        let (original, coding) = match name.rsplit_once('.') {
            Some((original, "br")) => (original, Coding::Brotli),
            Some((original, "gz")) => (original, Coding::Gzip),
            _ => (name, Coding::Identity),
        };
        files
            .entry(original.to_owned())
            .or_default()
            .insert(coding, load(&entry.path(), &mut remaining)?);
    }
    let mut scripts = false;
    for (name, variants) in files {
        if !variants.contains_key(&Coding::Identity) {
            return Err(invalid("compressed Wattwerk asset has no original"));
        }
        let media = match name.rsplit_once('.') {
            Some((_, "js")) => {
                scripts = true;
                "text/javascript"
            }
            Some((_, "css")) => "text/css",
            Some((_, "svg")) => "image/svg+xml",
            Some((_, "html")) => "text/html",
            Some((_, "woff2")) if variants.len() == 1 => "font/woff2",
            _ => return Err(invalid("unexpected Wattwerk asset type")),
        };
        routes.push(file_route(
            &format!("/assets/{name}"),
            Arc::new(variants),
            media,
            "public, max-age=31536000, immutable",
        )?);
    }
    if !scripts {
        return Err(invalid("missing Wattwerk JavaScript bundle"));
    }
    Ok(routes)
}
