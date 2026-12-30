//! A call of `requests.request`, `requests.get` and `requests.post` (requests 2.34.2,
//! `requests/api.py`, `requests/sessions.py`): a session of its own, the request it
//! prepares, the adapter that sends it, and the redirects it follows.
//!
//! The adapter is a [`Transport`]: [`Network`] sends over TCP as `HTTPAdapter.send` does
//! (urllib3 and `http.client`); a transport of fixtures answers as the parity harness
//! answers (`parity/rest/harness.py`, `EOS_PARITY_FIXTURES`), which replaces
//! `HTTPAdapter.send` and leaves the session as it is.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use crate::error::{Class, Error, Result, encode_below};
use crate::headers::Headers;
use crate::prepare::{Arguments, PreparedRequest, check_adapter, prepare_request};
use crate::response::{Response, get_encoding_from_headers};
use crate::url::{requote_uri, urljoin, urlparse};
use crate::websocket::WebSocket;
use crate::wire::{self, Pools, Timeout, WireResponse};

/// `DEFAULT_REDIRECT_LIMIT`.
const MAX_REDIRECTS: usize = 30;

/// The body of a [`Reply`], still to read.
#[derive(Debug)]
pub struct Body(BodyKind);

#[derive(Debug)]
enum BodyKind {
    /// Content the adapter already holds (`response._content`).
    Content(Vec<u8>),
    /// The body on the connection.
    Wire(Box<WireResponse>),
}

impl Body {
    /// Content the adapter holds already: read as it is, never decoded.
    #[must_use]
    pub fn content(content: Vec<u8>) -> Self {
        Self(BodyKind::Content(content))
    }

    pub(crate) fn wire(response: WireResponse) -> Self {
        Self(BodyKind::Wire(Box::new(response)))
    }

    /// `response.content` of the reference: the body read to its end and decoded; the
    /// connection goes back to the pool.
    fn read(&mut self, pools: &mut Pools) -> Result<Vec<u8>> {
        match &mut self.0 {
            BodyKind::Content(content) => Ok(std::mem::take(content)),
            BodyKind::Wire(response) => {
                let content = response.content()?;
                let done = std::mem::replace(&mut self.0, BodyKind::Content(Vec::new()));
                if let BodyKind::Wire(response) = done {
                    response.release(pools);
                }
                Ok(content)
            }
        }
    }

    /// Whether the reference keeps cookies of this response (a `Set-Cookie` of a response
    /// from the connection; the harness's responses have no `raw`).
    fn sets_cookies(&self, headers: &Headers) -> bool {
        matches!(self.0, BodyKind::Wire(_))
            && (headers.contains("set-cookie") || headers.contains("set-cookie2"))
    }
}

/// What an adapter answers: the head of the response and its body.
#[derive(Debug)]
pub struct Reply {
    /// `status_code`.
    pub status: u16,
    /// `reason`.
    pub reason: String,
    /// `headers`.
    pub headers: Headers,
    /// The body, still to read.
    pub body: Body,
}

/// What sends a prepared request: `HTTPAdapter.send` of the reference.
pub trait Transport {
    /// `merge_environment_settings` and the `.netrc` lookup of `prepare_request`: what the
    /// environment of the process changes about a call. Called once per call, after the
    /// request is prepared.
    ///
    /// # Errors
    ///
    /// `Unported` where the environment would change the request and the port does not
    /// follow it.
    fn check_environment(&self) -> Result<()> {
        Ok(())
    }

    /// Called when a call has ended, before its result is used.
    ///
    /// # Errors
    ///
    /// Replaces the result, e.g. of a call that nobody waits for any more.
    fn check_answer(&self) -> Result<()> {
        Ok(())
    }

    /// `adapter.send(request, timeout=timeout)`: the response head, the body still to read.
    ///
    /// # Errors
    ///
    /// The errors of the reference's adapter.
    fn send(
        &self,
        pools: &mut Pools,
        request: &PreparedRequest,
        timeout: &Timeout,
    ) -> Result<Reply>;

    /// Open a WebSocket to `url` (`ws://` or `wss://`), all of whose waits end at `deadline`.
    /// Our own addition for commands of Home Assistant. Only the network has it, so that a
    /// transport of fixtures never leaves the process.
    ///
    /// # Errors
    ///
    /// `Unported` without a network, else `ConnectionError`.
    fn websocket(&self, _url: &str, _deadline: Instant) -> Result<WebSocket> {
        Err(Error::unported("this transport opens no WebSocket"))
    }
}

/// The network: TCP, and TLS for https, as urllib3 and `http.client` send. TLS verifies
/// the certificate and the host name with the bundled Mozilla roots (`webpki-roots`).
#[derive(Clone, Debug, Default)]
pub struct Network {
    /// The TLS settings when a test trusts a root of its own; `None`: the bundled roots.
    tls: Option<Arc<rustls::ClientConfig>>,
}

impl Network {
    /// The network with the bundled roots: what every call site uses.
    #[must_use]
    pub fn new() -> Self {
        Network::default()
    }

    /// For tests only: the network that also trusts `root` (a DER certificate), so that a
    /// test can verify against a TLS server of its own on 127.0.0.1.
    ///
    /// # Errors
    ///
    /// `Unported` with the text of rustls when `root` is no certificate it takes as a
    /// root.
    #[doc(hidden)]
    pub fn trusting_also_for_tests(root: &[u8]) -> Result<Self> {
        let config = crate::tls::config(Some(root)).map_err(Error::unported)?;
        Ok(Network { tls: Some(config) })
    }

    /// The settings of the environment that would change a call, by the name that
    /// sets them: proxies (`*_proxy`), a CA bundle (`REQUESTS_CA_BUNDLE`,
    /// `CURL_CA_BUNDLE`) and a `.netrc` (`NETRC`, `~/.netrc`, `~/_netrc`).
    fn environment_settings() -> Vec<String> {
        let mut found = Vec::new();
        for (name, value) in std::env::vars_os() {
            let name = name.to_string_lossy().to_lowercase();
            // `no_proxy` alone changes nothing (requests reads it only with a proxy).
            if name.ends_with("_proxy") && name != "no_proxy" && !value.is_empty() {
                found.push(name);
            }
        }
        for name in ["REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE"] {
            if std::env::var_os(name).is_some_and(|v| !v.is_empty()) {
                found.push(name.to_owned());
            }
        }
        let netrc: Vec<PathBuf> = match std::env::var_os("NETRC") {
            Some(path) => vec![PathBuf::from(path)],
            None => std::env::var_os("HOME")
                .map(|home| {
                    let home = PathBuf::from(home);
                    vec![home.join(".netrc"), home.join("_netrc")]
                })
                .unwrap_or_default(),
        };
        for path in netrc {
            if path.exists() {
                found.push(path.display().to_string());
            }
        }
        found
    }
}

impl Transport for Network {
    fn check_environment(&self) -> Result<()> {
        let found = Self::environment_settings();
        if found.is_empty() {
            Ok(())
        } else {
            Err(Error::unported(format!(
                "settings of the environment requests would follow (proxies, a CA bundle, \
                 a .netrc) are not ported: {}",
                found.join(", ")
            )))
        }
    }

    fn send(
        &self,
        pools: &mut Pools,
        request: &PreparedRequest,
        timeout: &Timeout,
    ) -> Result<Reply> {
        let response = wire::send(pools, request, timeout, self.tls.as_ref())?;
        Ok(Reply {
            status: response.status,
            reason: response.reason.clone(),
            headers: response.headers.clone(),
            body: Body::wire(response),
        })
    }

    fn websocket(&self, url: &str, deadline: Instant) -> Result<WebSocket> {
        self.check_environment()?;
        WebSocket::connect(url, self.tls.as_ref(), deadline)
    }
}

/// A response whose body is still to read.
struct Pending {
    response: Response,
    body: Option<Body>,
    sets_cookies: bool,
}

impl Pending {
    /// `response.content`: read once.
    fn content(&mut self, pools: &mut Pools) -> Result<()> {
        if let Some(mut body) = self.body.take() {
            self.response.content = body.read(pools)?;
        }
        Ok(())
    }

    /// `resp.content` inside `resolve_redirects`: the errors of reading or decoding the
    /// body are caught and the body read raw.
    fn content_of_redirect(&mut self, pools: &mut Pools) -> Result<()> {
        match self.content(pools) {
            Err(error)
                if matches!(
                    error.class(),
                    Class::ChunkedEncodingError | Class::ContentDecodingError | Class::RuntimeError
                ) =>
            {
                Err(Error::unported(format!(
                    "a redirect response whose body fails ({}: {}), read raw by requests",
                    error.class().name(),
                    error.message()
                )))
            }
            other => other,
        }
    }
}

/// One call: the pools of its session.
struct Call<'a> {
    transport: &'a dyn Transport,
    pools: Pools,
    timeout: Timeout,
}

impl Call<'_> {
    /// `adapter.send` and `build_response`.
    fn adapter_send(&mut self, request: &PreparedRequest) -> Result<Pending> {
        check_adapter(&request.url)?;
        let reply = self
            .transport
            .send(&mut self.pools, request, &self.timeout)?;
        let sets_cookies = reply.body.sets_cookies(&reply.headers);
        let encoding = get_encoding_from_headers(&reply.headers);
        Ok(Pending {
            response: Response {
                status_code: reply.status,
                reason: reply.reason,
                headers: reply.headers,
                url: request.url.clone(),
                encoding,
                content: Vec::new(),
                history: Vec::new(),
                request: request.clone(),
            },
            body: Some(reply.body),
            sets_cookies,
        })
    }

    /// `Session.send(request, allow_redirects=False)`: the response, its next hop computed
    /// (`r._next`), its content read.
    fn send_one(
        &mut self,
        request: &PreparedRequest,
    ) -> Result<(Pending, Option<PreparedRequest>)> {
        let mut pending = self.adapter_send(request)?;
        let next = self.next_hop(&mut pending, request)?;
        pending.content(&mut self.pools)?;
        Ok((pending, next))
    }

    /// One turn of `resolve_redirects` up to the request it sends: `None` without a
    /// redirect target.
    fn next_hop(
        &mut self,
        pending: &mut Pending,
        request: &PreparedRequest,
    ) -> Result<Option<PreparedRequest>> {
        // `while url:` of `resolve_redirects`: an empty target is none.
        let Some(location) = redirect_target(&pending.response)?.filter(|l| !l.is_empty()) else {
            return Ok(None);
        };
        let previous_fragment = urlparse(&request.url, "")?.fragment;
        pending.content_of_redirect(&mut self.pools)?;
        let response = &pending.response;
        let mut url = location;
        if url.starts_with("//") {
            let scheme = urlparse(&response.url, "")?.scheme;
            url = format!("{scheme}:{url}");
        }
        let mut parsed = urlparse(&url, "")?;
        if parsed.fragment.is_empty() && !previous_fragment.is_empty() {
            parsed.fragment = previous_fragment;
        }
        let url = parsed.geturl();
        let url = if parsed.netloc.is_empty() {
            urljoin(&response.url, &requote_uri(&url)?)?
        } else {
            requote_uri(&url)?
        };
        let mut next = request.clone();
        next.url = url;
        // rebuild_method.
        let status = response.status_code;
        if (status == 303 || status == 302) && next.method != "HEAD" {
            next.method = "GET".to_owned();
        }
        if status == 301 && next.method == "POST" {
            next.method = "GET".to_owned();
        }
        if status != 307 && status != 308 {
            for header in ["Content-Length", "Content-Type", "Transfer-Encoding"] {
                next.headers.remove(header);
            }
            next.body = None;
        }
        next.headers.remove("Cookie");
        // rebuild_proxies (no proxies: see `Network::check_environment`) and rebuild_auth.
        next.headers.remove("Proxy-Authorization");
        if next.headers.contains("Authorization")
            && should_strip_auth(&response.request.url, &next.url)?
        {
            next.headers.remove("Authorization");
        }
        Ok(Some(next))
    }

    /// `Session.send(request)` with `allow_redirects`.
    fn send(&mut self, request: &PreparedRequest, allow_redirects: bool) -> Result<Response> {
        let mut pending = self.adapter_send(request)?;
        if !allow_redirects {
            self.next_hop(&mut pending, request)?;
            pending.content(&mut self.pools)?;
            return Ok(pending.response);
        }
        let mut history: Vec<Response> = Vec::new();
        let mut next = self.next_hop(&mut pending, request)?;
        let mut cookies = pending.sets_cookies;
        while let Some(hop) = next {
            if history.len() >= MAX_REDIRECTS {
                let mut response = pending.response;
                response.history = history;
                return Err(Error::new(
                    Class::TooManyRedirects,
                    format!("Exceeded {MAX_REDIRECTS} redirects."),
                )
                .with_response(response));
            }
            if cookies {
                return Err(Error::unported(
                    "a redirect after a response that sets cookies (the cookie jar of the \
                     session) is not ported",
                ));
            }
            history.push(pending.response);
            let (sent, after) = self.send_one(&hop)?;
            pending = sent;
            cookies |= pending.sets_cookies;
            next = after;
        }
        pending.content(&mut self.pools)?;
        let mut response = pending.response;
        response.history = history;
        Ok(response)
    }
}

/// `get_redirect_target`: the `Location` of a redirect, its Latin-1 bytes read as UTF-8.
fn redirect_target(response: &Response) -> Result<Option<String>> {
    if !response.is_redirect() {
        return Ok(None);
    }
    let location = response.headers.get("location").unwrap_or_default();
    let bytes = encode_below("latin-1", location, 256)?;
    eos_time::pystr::decode_utf8(&bytes)
        .map(Some)
        .map_err(|error| Error::new(Class::UnicodeDecodeError, error.message))
}

/// `SessionRedirectMixin.should_strip_auth`.
fn should_strip_auth(old_url: &str, new_url: &str) -> Result<bool> {
    let old = crate::url::urlsplit(old_url)?;
    let new = crate::url::urlsplit(new_url)?;
    if old.hostname() != new.hostname() {
        return Ok(true);
    }
    let (old_port, new_port) = (old.port()?, new.port()?);
    if old.scheme == "http"
        && matches!(old_port, Some(80) | None)
        && new.scheme == "https"
        && matches!(new_port, Some(443) | None)
    {
        return Ok(false);
    }
    let changed_port = old_port != new_port;
    let changed_scheme = old.scheme != new.scheme;
    let default = match old.scheme.as_str() {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    };
    let is_default = |port: Option<u16>| port.is_none() || port == default;
    if !changed_scheme && is_default(old_port) && is_default(new_port) {
        return Ok(false);
    }
    Ok(changed_port || changed_scheme)
}

/// `requests.request(method, url, **arguments)`.
///
/// # Errors
///
/// The exceptions of the reference, see [`Error`]; `Unported` where the port refuses.
pub fn request(
    transport: &dyn Transport,
    method: &str,
    url: &str,
    arguments: &Arguments,
) -> Result<Response> {
    let prepared = prepare_request(method, url, arguments)?;
    transport.check_environment()?;
    let mut call = Call {
        transport,
        pools: Pools::default(),
        timeout: arguments.timeout,
    };
    let answer = call.send(&prepared, arguments.allow_redirects.unwrap_or(true));
    transport.check_answer()?;
    answer
}

/// `requests.get(url, **arguments)`.
///
/// # Errors
///
/// See [`request`].
pub fn get(transport: &dyn Transport, url: &str, arguments: &Arguments) -> Result<Response> {
    request(transport, "GET", url, arguments)
}

/// `requests.post(url, **arguments)`.
///
/// # Errors
///
/// See [`request`].
pub fn post(transport: &dyn Transport, url: &str, arguments: &Arguments) -> Result<Response> {
    request(transport, "POST", url, arguments)
}
