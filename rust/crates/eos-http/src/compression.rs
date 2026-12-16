//! HTTP content negotiation for Wattwerk's build artifacts and large data reads.

use crate::request::Request;
use crate::response::Response;
use tokio::sync::Semaphore;

/// Ties prefer a compressed representation, with Brotli ahead of gzip.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Coding {
    Identity,
    Gzip,
    Brotli,
    Zstd,
}

impl Coding {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Gzip => "gzip",
            Self::Brotli => "br",
            Self::Zstd => "zstd",
        }
    }
}

/// RFC 9110 §12.4.2, in thousandths. Never treat an invalid weight as permission.
fn weight(parameter: &str) -> Option<u16> {
    let (key, value) = parameter.split_once('=')?;
    if !key.trim().eq_ignore_ascii_case("q") {
        return None;
    }
    let value = value.trim();
    let (integer, digits) = value.split_once('.').unwrap_or((value, ""));
    if digits.len() > 3 || !digits.bytes().all(|d| d.is_ascii_digit()) {
        return None;
    }
    let fraction = digits
        .bytes()
        .zip([100, 10, 1])
        .map(|(d, place)| u16::from(d - b'0') * place)
        .sum();
    match integer {
        "0" => Some(fraction),
        "1" if fraction == 0 => Some(1000),
        _ => None,
    }
}

#[derive(Default)]
pub(crate) struct Preferences {
    br: Option<u16>,
    gzip: Option<u16>,
    zstd: Option<u16>,
    identity: Option<u16>,
    other: Option<u16>,
}

impl Preferences {
    pub(crate) fn read(request: &Request) -> Self {
        let mut prefs = Self::default();
        for line in request.header_list("accept-encoding") {
            for entry in line.split(',') {
                let (name, q) = match entry.split_once(';') {
                    Some((name, params)) => (name, weight(params).unwrap_or(0)),
                    None => (entry, 1000),
                };
                let slot = match name.trim().to_ascii_lowercase().as_str() {
                    "br" => &mut prefs.br,
                    "gzip" | "x-gzip" => &mut prefs.gzip,
                    "zstd" => &mut prefs.zstd,
                    "identity" => &mut prefs.identity,
                    "*" => &mut prefs.other,
                    _ => continue,
                };
                *slot = Some(slot.unwrap_or(0).max(q));
            }
        }
        prefs
    }

    /// An implicit identity representation is the fallback unless explicitly
    /// excluded. A named coding always overrides the wildcard (RFC 9110 §12.5.3).
    fn quality(&self, coding: Coding) -> u16 {
        match coding {
            Coding::Identity => self.identity.unwrap_or(u16::from(self.other != Some(0))),
            Coding::Gzip => self.gzip.or(self.other).unwrap_or(0),
            Coding::Brotli => self.br.or(self.other).unwrap_or(0),
            Coding::Zstd => self.zstd.or(self.other).unwrap_or(0),
        }
    }

    pub(crate) fn best(&self, available: impl IntoIterator<Item = Coding>) -> Option<Coding> {
        available
            .into_iter()
            .map(|coding| (self.quality(coding), coding))
            .filter(|(quality, _)| *quality > 0)
            .max()
            .map(|(_, coding)| coding)
    }
}

/// No acceptable body encoding, including identity.
pub(crate) fn not_acceptable() -> Response {
    Response::new(406, Vec::new(), None, &[("vary", "Accept-Encoding")])
}

const MIN_JSON_BYTES: usize = 4096;
// Each encoder owns a working buffer. Keep CPU and memory bounded on small hosts.
static ENCODERS: Semaphore = Semaphore::const_new(2);

fn compress(body: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut compressor = zstd::bulk::Compressor::new(3)?;
    compressor.window_log(23)?; // Maximum HTTP window of 8 MiB (RFC 9659).
    compressor.compress(body)
}

/// Run after serialization so the published response and its identity length
/// stay unchanged. A second Vary field preserves any existing cache dimensions.
pub(crate) async fn json(
    request: &Request,
    mut response: Response,
) -> Result<Response, tokio::task::JoinError> {
    if response.status != 200
        || response.header("content-type") != Some(b"application/json")
        || response.header("content-encoding").is_some()
    {
        return Ok(response);
    }
    let prefs = Preferences::read(request);
    let identity = prefs.quality(Coding::Identity) > 0;
    if response.body.len() < MIN_JSON_BYTES {
        return Ok(if identity { response } else { not_acceptable() });
    }
    response
        .headers
        .push(("vary".into(), b"Accept-Encoding".to_vec()));
    match prefs.best([Coding::Identity, Coding::Zstd]) {
        None => return Ok(not_acceptable()),
        Some(Coding::Zstd) => {}
        _ => return Ok(response),
    }
    let permit = ENCODERS
        .acquire()
        .await
        .expect("static encoder semaphore is never closed");
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        match compress(&response.body) {
            Ok(bytes) if !identity || bytes.len() < response.body.len() => {
                response.body = bytes;
                response
                    .headers
                    .retain(|(name, _)| name != "content-length");
                response.headers.push((
                    "content-length".into(),
                    response.body.len().to_string().into_bytes(),
                ));
                response
                    .headers
                    .push(("content-encoding".into(), b"zstd".to_vec()));
                response
            }
            _ if identity => response,
            _ => not_acceptable(),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::{Request, Response, json};

    #[tokio::test(flavor = "current_thread")]
    async fn only_successful_unencoded_json_is_eligible() {
        let request = Request {
            headers: vec![(b"accept-encoding".to_vec(), b"zstd".to_vec())],
            ..Request::default()
        };
        let data = format!("\"{}\"", "sample ".repeat(700)).into_bytes();
        for reply in [
            Response::json_bytes(400, data.clone(), &[]),
            Response::json_bytes(200, data.clone(), &[("content-encoding", "gzip")]),
            Response::new(200, data.clone(), Some("text/plain"), &[]),
        ] {
            assert_eq!(json(&request, reply.clone()).await.unwrap(), reply);
        }
        let reply = Response::json_bytes(200, data, &[("vary", "Origin")]);
        let encoded = json(&request, reply).await.unwrap();
        let vary: Vec<_> = encoded
            .headers
            .iter()
            .filter(|(name, _)| name == "vary")
            .map(|(_, value)| value.as_slice())
            .collect();
        assert_eq!(vary, [b"Origin".as_slice(), b"Accept-Encoding"]);
    }
}
