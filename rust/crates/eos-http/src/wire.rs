//! The server: uvicorn 0.58 with `httptools` (`HttpToolsProtocol`, `RequestResponseCycle`)
//! as `akkudoktoreos.server.eos` runs it, on one event loop.
//!
//! A connection is one task, a state machine of uvicorn's protocol object:
//!
//! - Every chunk read is parsed at once to its end, as `llhttp` does in `feed_data`: a head
//!   becomes a request cycle, body bytes go to the cycle being parsed. A chunk llhttp
//!   refuses is answered with uvicorn's 400 at once, also before the answers of earlier
//!   requests of the same connection that are not sent yet, and the connection closes.
//! - The first cycle runs; the cycles parsed while it runs wait in the pipeline, and
//!   reading pauses until it is answered (`flow.pause_reading`). Reading also pauses while
//!   the body of a cycle that does not read it holds more than 64 KiB (`HIGH_WATER_LIMIT`).
//! - A route that reads the body (FastAPI's body parameter) gets `100 Continue` first if
//!   the client asked for it (`receive`), then waits for the whole body; other routes run
//!   at once, and the rest of their body is discarded after the answer.
//! - After a request without keep-alive the parser takes no more bytes; the connection
//!   closes after its answer. After an upgrade request other than WebSocket it takes no
//!   more bytes either (`HPE_PAUSED_UPGRADE`), with the warning `Unsupported upgrade
//!   request.` for every chunk.
//! - After an answer with an empty pipeline the keep-alive timer starts (5 s); any chunk
//!   read stops it. A separate head timer also covers a new connection.
//! - The client closing the connection (end of stream or an error) ends reading. A
//!   handler that runs is not cancelled (a thread of Python is not either): it finishes,
//!   its answer is dropped, the pipeline is never started.
//! - At shutdown an idle connection closes; one whose last cycle is not answered gets
//!   `connection: close` on that answer (`HttpToolsProtocol.shutdown`).

use std::collections::VecDeque;
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::app::App;
use crate::log::LogRecord;
use crate::parse::{self, BodyState, Head, HeadScanner, Parsed};
use crate::pyurl;
use crate::request::Request;
use crate::response::Response;
use crate::router::Routed;
use crate::status;
use crate::websocket;

/// How long the listener rests after a failed `accept` (`ACCEPT_RETRY_DELAY` of asyncio).
pub const ACCEPT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// `HIGH_WATER_LIMIT` of `uvicorn.protocols.http.flow_control`.
const HIGH_WATER_LIMIT: usize = 65_536;

/// The bytes asyncio reads at most at once (`uvloop`'s read buffer).
const READ_SIZE: usize = 256 * 1024;

/// The read buffer of a connection while no more bytes wait.
const READ_START: usize = 16 * 1024;

/// The buffer a connection reads into: [`READ_START`] bytes, grown towards [`READ_SIZE`]
/// only while a read fills it and more bytes wait, and given back after the bytes are
/// parsed. One read takes as much as uvloop's 256 KiB read would, so the bytes the parser
/// sees at once are the same.
struct ReadBuffer {
    data: Vec<u8>,
}

impl ReadBuffer {
    fn new() -> Self {
        Self {
            data: vec![0; READ_START],
        }
    }

    /// Wait for bytes, then take those that wait, up to [`READ_SIZE`]; their number (0 at
    /// the end of the stream). Cancel-safe: nothing is awaited after the first read.
    async fn read(&mut self, reader: &mut OwnedReadHalf) -> std::io::Result<usize> {
        let mut filled = reader.read(&mut self.data).await?;
        while filled == self.data.len() && self.data.len() < READ_SIZE {
            let grown = (self.data.len() * 2).min(READ_SIZE);
            self.data.resize(grown, 0);
            match reader.try_read(self.data.get_mut(filled..).unwrap_or_default()) {
                Ok(0) | Err(_) => break,
                Ok(count) => filled += count,
            }
        }
        Ok(filled)
    }

    /// The first `count` bytes.
    fn bytes(&self, count: usize) -> &[u8] {
        self.data.get(..count).unwrap_or_default()
    }

    /// Give back what a read grew.
    fn release(&mut self) {
        if self.data.len() > READ_START {
            self.data.truncate(READ_START);
            self.data.shrink_to_fit();
        }
    }

    /// The bytes held.
    #[cfg(test)]
    fn capacity(&self) -> usize {
        self.data.capacity()
    }
}

/// The message of uvicorn's 400 answer.
const INVALID_REQUEST: &str = "Invalid HTTP request received.";

/// The settings of the server that change what it sends.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// `timeout_keep_alive`: seconds an idle kept-alive connection stays open (5).
    pub keep_alive: Duration,
    /// The `server: uvicorn` header (`server_header=True`).
    pub server_header: bool,
    /// The `date` header (`date_header=True`).
    pub date_header: bool,
    /// The `uvicorn.access` line of every answer (`access_log=True`, the default of
    /// uvicorn and what `eos.py` passes; the parity server runs with `False`).
    pub access_log: bool,
    /// The most connections served at once (1,024); beyond it the listener is not polled
    /// until a connection ends, and the kernel's backlog holds the next ones. `None`: no
    /// limit, as the reference (`limit_concurrency=None`).
    pub max_connections: Option<usize>,
    /// The longest a request head may take, from its first byte to its end, and a new
    /// connection to send its first byte (120 s). Past it the connection is closed
    /// without an answer, as by the keep-alive timer. `None`: no limit, as the reference.
    pub head_timeout: Option<Duration>,
    /// The longest a body being read may go without a byte (120 s); past it the
    /// connection is closed without an answer. `None`: no limit, as the reference.
    pub body_idle_timeout: Option<Duration>,
    /// Maximum decoded body bytes for a route that reads its body (32 MiB).
    /// Larger requests get 413 and close. `None` disables the limit.
    pub max_body: Option<usize>,
    /// Time to finish open connections after shutdown begins (30 s).
    /// `None` lets them finish without a deadline, as in the reference.
    pub shutdown_timeout: Option<Duration>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            keep_alive: Duration::from_secs(5),
            server_header: true,
            date_header: true,
            access_log: true,
            max_connections: Some(1024),
            head_timeout: Some(Duration::from_secs(120)),
            body_idle_timeout: Some(Duration::from_secs(120)),
            max_body: Some(32 << 20),
            shutdown_timeout: Some(Duration::from_secs(30)),
        }
    }
}

/// The message of uvicorn's access line (`httptools_impl.py`): `'%s - "%s %s HTTP/%s" %d'`
/// of `get_client_addr`, the method, `get_path_with_query_string` (the path and the query
/// as sent, a `"` as `%22`), the HTTP version and the status.
fn access_line(request: &Request, status: u16) -> String {
    let client = request
        .client
        .as_ref()
        .map_or_else(String::new, |(host, port)| format!("{host}:{port}"));
    let mut target = pyurl::decode_latin1(&request.raw_path);
    if !request.query_string.is_empty() {
        target.push('?');
        target.push_str(&pyurl::decode_latin1(&request.query_string));
    }
    let target = target.replace('"', "%22");
    format!(
        "{client} - \"{} {target} HTTP/{}\" {status}",
        request.method, request.http_version
    )
}

/// `email.utils.formatdate(time, usegmt=True)`: `Sun, 13 Dec 2026 10:00:00 GMT`.
pub fn http_date(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let days = seconds / 86_400;
    let rest = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday = WEEKDAYS[usize::try_from(days % 7).unwrap_or(0)];
    let month_name = MONTHS[usize::try_from(month.saturating_sub(1))
        .unwrap_or(0)
        .min(11)];
    format!(
        "{weekday}, {day:02} {month_name} {year:04} {:02}:{:02}:{:02} GMT",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The proleptic Gregorian date of a day count since 1970-01-01 (not before it).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

/// uvicorn's `server_state.default_headers`: `date`, then `server`.
fn default_headers(config: &ServerConfig) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut headers = Vec::new();
    if config.date_header {
        headers.push((b"date".to_vec(), http_date(SystemTime::now()).into_bytes()));
    }
    if config.server_header {
        headers.push((b"server".to_vec(), b"uvicorn".to_vec()));
    }
    headers
}

/// Serve connections from `listener` until `shutdown` completes, then wait for the
/// connections to end, dropping any still open at the shutdown deadline.
///
/// A failed `accept` (out of file descriptors, `EMFILE`) is logged and the listener rests
/// for [`ACCEPT_RETRY_DELAY`] before the next one, as asyncio's `_accept_connection` does;
/// an aborted connection is skipped.
///
/// # Errors
///
/// None at present: a failing `accept` is retried.
pub async fn serve(
    app: Arc<App>,
    listener: TcpListener,
    config: ServerConfig,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    serve_listeners(app, vec![listener], config, shutdown).await
}

/// Serve all addresses resolved for a host under one connection limit and
/// shutdown deadline. Rotate the first listener after every accepted connection.
///
/// # Errors
///
/// Returns an input error if no listener was supplied.
pub async fn serve_listeners(
    app: Arc<App>,
    listeners: Vec<TcpListener>,
    config: ServerConfig,
    shutdown: impl Future<Output = ()>,
) -> std::io::Result<()> {
    if listeners.is_empty() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "No HTTP listeners",
        ));
    }
    let mut first = 0;
    let config = Arc::new(config);
    let (stop, stopped) = watch::channel(false);
    let mut connections = JoinSet::new();
    tokio::pin!(shutdown);
    let mut resting: Option<Instant> = None;
    loop {
        tokio::select! {
            () = &mut shutdown => break,
            accepted = std::future::poll_fn(|cx| {
                for offset in 0..listeners.len() {
                    let i = (first + offset) % listeners.len();
                    let accepted = listeners[i].poll_accept(cx);
                    if accepted.is_ready() {
                        first = (i + 1) % listeners.len();
                        return accepted;
                    }
                }
                std::task::Poll::Pending
            }), if resting.is_none()
                && config.max_connections.is_none_or(|max| connections.len() < max) => match accepted {
                Ok((stream, peer)) => {
                    let app = Arc::clone(&app);
                    let config = Arc::clone(&config);
                    let stopped = stopped.clone();
                    connections.spawn(async move {
                        connection(app, stream, peer, config, stopped).await;
                    });
                }
                Err(error) if matches!(
                    error.kind(),
                    ErrorKind::ConnectionAborted
                        | ErrorKind::ConnectionReset
                        | ErrorKind::Interrupted
                        | ErrorKind::WouldBlock
                ) => {}
                Err(error) => {
                    app.log.log(LogRecord::asyncio_error(
                        "socket.accept() out of system resource",
                        "OSError",
                        &error.to_string(),
                    ));
                    resting = Some(Instant::now() + ACCEPT_RETRY_DELAY);
                }
            },
            () = sleep_until(resting), if resting.is_some() => resting = None,
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
    drop(listeners);
    let _ = stop.send(true);
    let drain = async { while connections.join_next().await.is_some() {} };
    if let Some(limit) = config.shutdown_timeout {
        if tokio::time::timeout(limit, drain).await.is_err() {
            connections.shutdown().await;
        }
    } else {
        drain.await;
    }
    Ok(())
}

/// Completes at the first `SIGTERM` or `SIGINT` (uvicorn's `handle_exit`): the server
/// stops accepting and ends when its connections have ended. A signal that cannot be
/// watched is never received.
pub async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let terminate = signal(SignalKind::terminate());
    let interrupt = signal(SignalKind::interrupt());
    match (terminate, interrupt) {
        (Ok(mut terminate), Ok(mut interrupt)) => {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        }
        (Ok(mut only), Err(_)) | (Err(_), Ok(mut only)) => {
            only.recv().await;
        }
        (Err(_), Err(_)) => std::future::pending().await,
    }
}

/// One request of a connection, from its head to its answer.
struct Cycle {
    request: Request,
    keep_alive: bool,
    expect_continue: bool,
    more_body: bool,
    too_large: bool,
    /// Resolved at the head so we know whether the body limit applies.
    routed: Routed,
}

/// Where the parser is.
enum ParseState {
    /// Before a request head.
    Head,
    /// In the body of the last cycle; its bytes are dropped if that cycle is answered.
    Body(BodyState),
    /// The parser takes no more bytes: after a request without keep-alive.
    Closed,
    /// The parser takes no more bytes: after an upgrade request uvicorn does not upgrade.
    Upgraded,
}

/// The future of a running cycle.
type Running = Pin<Box<dyn Future<Output = Response> + Send>>;

/// What the parser asks the connection to do after a chunk.
enum Fed {
    /// Go on.
    Continue,
    /// Answer with the 400 and close.
    BadRequest,
    /// The route would read more than the configured body limit.
    TooLarge,
    /// Answer a WebSocket upgrade request and close.
    WebSocket(Head),
}

/// The state of one connection.
struct Connection {
    app: Arc<App>,
    config: Arc<ServerConfig>,
    server: Option<(String, u16)>,
    client: Option<(String, u16)>,
    buffer: Vec<u8>,
    /// Where the head being received ends (`buffer` holds it from its first byte).
    head: HeadScanner,
    parse: ParseState,
    /// The last cycle still takes body bytes (it is not answered).
    body_target: bool,
    cycles: VecDeque<Cycle>,
    running: Option<Running>,
    /// The keep-alive timer.
    deadline: Option<Instant>,
    /// When the head or the body being received has taken too long
    /// (`ServerConfig::head_timeout`, `body_idle_timeout`); it runs only while the
    /// connection reads.
    request_deadline: Option<Instant>,
    /// The heads parsed so far.
    heads: u64,
    closing: bool,
    /// The head being parsed asks for an upgrade (llhttp's `should_upgrade`).
    upgrade_pending: bool,
    /// The head being parsed keeps the connection alive.
    keep_alive_pending: bool,
}

/// The `(host, port)` of an address as asyncio gives it.
fn address(addr: SocketAddr) -> (String, u16) {
    (addr.ip().to_string(), addr.port())
}

/// Serve one connection.
async fn connection(
    app: Arc<App>,
    stream: TcpStream,
    peer: SocketAddr,
    config: Arc<ServerConfig>,
    mut stopped: watch::Receiver<bool>,
) {
    let _ = stream.set_nodelay(true);
    let server = stream.local_addr().ok().map(address);
    let (mut reader, mut writer) = stream.into_split();
    let request_deadline = config.head_timeout.map(|timeout| Instant::now() + timeout);
    let mut state = Connection {
        app,
        config,
        server,
        client: Some(address(peer)),
        buffer: Vec::new(),
        head: HeadScanner::default(),
        parse: ParseState::Head,
        body_target: false,
        cycles: VecDeque::new(),
        running: None,
        deadline: None,
        request_deadline,
        heads: 0,
        closing: false,
        upgrade_pending: false,
        keep_alive_pending: true,
    };
    let mut chunk = ReadBuffer::new();
    let mut shutting_down = false;
    let mut peer_closed = false;
    let mut was_timing = false;
    loop {
        state.start(&mut writer).await;
        if state.closing {
            break;
        }
        let reading = state.reading();
        // An incomplete next request must not time out an earlier handler.
        let timing = reading && state.running.is_none();
        if timing && !was_timing {
            state.restart_request_timer(Instant::now());
        }
        was_timing = timing;
        let deadline = state.deadline;
        let request_deadline = state.request_deadline.filter(|_| timing);
        tokio::select! {
            read = chunk.read(&mut reader), if reading => {
                match read {
                    Ok(0) | Err(_) => {
                        peer_closed = true;
                        break;
                    }
                    Ok(count) => {
                        state.deadline = None;
                        let head_pending =
                            matches!(state.parse, ParseState::Head) && !state.buffer.is_empty();
                        let heads = state.heads;
                        let fed = state.feed(chunk.bytes(count));
                        chunk.release();
                        match fed {
                            Fed::Continue => {
                                state.request_timer(head_pending, heads, Instant::now());
                            }
                            Fed::TooLarge => {
                                // Both framing paths have queued the offending request.
                                // Preserve the order of earlier replies on this connection.
                                if let Some(last) = state.cycles.back_mut() {
                                    last.too_large = true;
                                    last.request.body = Vec::new();
                                }
                            }
                            Fed::BadRequest => {
                                state.refuse(&mut writer, 400, INVALID_REQUEST).await;
                                state.closing = true;
                            }
                            Fed::WebSocket(head) => {
                                let answer = websocket::answer(&head, &http_date(SystemTime::now()));
                                let _ = writer.write_all(&answer).await;
                                state.closing = true;
                            }
                        }
                    }
                }
            }
            response = run(&mut state.running), if state.running.is_some() => {
                state.running = None;
                state.respond(response, &mut writer).await;
            }
            () = sleep_until(deadline), if deadline.is_some() => {
                state.closing = true;
            }
            () = sleep_until(request_deadline), if request_deadline.is_some() => {
                state.closing = true;
            }
            changed = stopped.changed(), if !shutting_down => {
                shutting_down = true;
                if changed.is_ok() {
                    if state.cycles.is_empty() {
                        state.closing = true;
                    } else if let Some(last) = state.cycles.back_mut() {
                        last.keep_alive = false;
                    }
                }
            }
        }
    }
    let _ = writer.shutdown().await;
    // A handler that runs finishes; its answer goes nowhere. uvicorn logs its access
    // line when the server closed the connection (after a refused request), not when the
    // client did (`send` returns at once once `disconnected` is set).
    if let Some(running) = state.running.take() {
        let response = running.await;
        if state.config.access_log
            && !peer_closed
            && let Some(cycle) = state.cycles.front()
        {
            state.app.log.log(LogRecord::uvicorn_access(&access_line(
                &cycle.request,
                response.status,
            )));
        }
    }
}

/// The answer of the running cycle (the branch of `select!` is disabled without one).
async fn run(running: &mut Option<Running>) -> Response {
    match running {
        Some(running) => running.await,
        None => std::future::pending().await,
    }
}

/// Sleep until a deadline (the branch is disabled without one).
async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

impl Connection {
    /// Whether the connection reads (`flow.pause_reading` and `resume_reading`).
    fn reading(&self) -> bool {
        if self.closing || self.cycles.len() > 1 {
            return false;
        }
        match self.cycles.front() {
            Some(cycle) => {
                self.app.reads_body(&cycle.routed) || cycle.request.body.len() <= HIGH_WATER_LIMIT
            }
            None => true,
        }
    }

    /// The request timer after a read at `now`: from the first byte of a head
    /// (`head_pending`: the head of `heads` already had bytes before the read), from the
    /// last byte of a body, none between requests.
    fn request_timer(&mut self, head_pending: bool, heads: u64, now: Instant) {
        self.request_deadline = match &self.parse {
            ParseState::Head if self.buffer.is_empty() => None,
            ParseState::Head if head_pending && heads == self.heads => self.request_deadline,
            ParseState::Head => self.config.head_timeout.map(|timeout| now + timeout),
            ParseState::Body(body) if *body != BodyState::Done => {
                self.config.body_idle_timeout.map(|timeout| now + timeout)
            }
            ParseState::Body(_) | ParseState::Closed | ParseState::Upgraded => None,
        };
    }

    /// Start a running request timer again at `now`, when reading resumes.
    fn restart_request_timer(&mut self, now: Instant) {
        if self.request_deadline.is_none() {
            return;
        }
        self.request_deadline = match &self.parse {
            ParseState::Head => self.config.head_timeout,
            ParseState::Body(_) => self.config.body_idle_timeout,
            ParseState::Closed | ParseState::Upgraded => None,
        }
        .map(|timeout| now + timeout);
    }

    /// Parse a chunk to its end (`feed_data`).
    fn feed(&mut self, data: &[u8]) -> Fed {
        match self.parse {
            ParseState::Closed => return Fed::Continue,
            ParseState::Upgraded => {
                self.app
                    .log
                    .log(LogRecord::uvicorn_warning("Unsupported upgrade request."));
                return Fed::Continue;
            }
            ParseState::Head | ParseState::Body(_) => {}
        }
        self.buffer.extend_from_slice(data);
        loop {
            match &mut self.parse {
                ParseState::Closed | ParseState::Upgraded => {
                    self.buffer.clear();
                    return Fed::Continue;
                }
                ParseState::Head => {
                    if self.buffer.is_empty() {
                        return Fed::Continue;
                    }
                    match self.head.scan(&self.buffer) {
                        Parsed::Incomplete => return Fed::Continue,
                        Parsed::Invalid => return Fed::BadRequest,
                        Parsed::Complete(head, used) => {
                            self.buffer.drain(..used);
                            if self.buffer.is_empty() {
                                // Give back what a long head grew.
                                self.buffer = Vec::new();
                            }
                            if let Some(fed) = self.headers_complete(head) {
                                return fed;
                            }
                        }
                    }
                }
                ParseState::Body(body) => {
                    let cycle = self.cycles.back_mut().filter(|_| self.body_target);
                    let limit = cycle
                        .as_ref()
                        .filter(|c| self.app.reads_body(&c.routed))
                        .and(self.config.max_body);
                    let out = cycle.map(|c| &mut c.request.body);
                    let used = match parse::read_body_limited(body, &self.buffer, out, limit) {
                        Ok(used) => used,
                        Err(parse::BodyError::Invalid) => return Fed::BadRequest,
                        Err(parse::BodyError::TooLarge) => return Fed::TooLarge,
                    };
                    let done = *body == BodyState::Done;
                    self.buffer.drain(..used);
                    if !done {
                        return Fed::Continue;
                    }
                    if let Some(fed) = self.message_complete() {
                        return fed;
                    }
                }
            }
        }
    }

    /// `on_headers_complete`: a new cycle, or the WebSocket answer.
    fn headers_complete(&mut self, head: Head) -> Option<Fed> {
        self.heads += 1;
        let websocket = head.upgrade && head.upgrade_protocol().as_deref() == Some(b"websocket");
        if websocket {
            return Some(Fed::WebSocket(head));
        }
        let Some(target) = parse::parse_target(&head.target) else {
            return Some(Fed::BadRequest);
        };
        let request = Request::from_head(
            &head,
            &target.path,
            &target.query,
            self.server.clone(),
            self.client.clone(),
        );
        let routed = self.app.resolve(&request);
        let too_large = matches!((head.framing, self.config.max_body),
            (parse::Framing::Length(length), Some(limit)) if length > limit as u64)
            && self.app.reads_body(&routed);
        self.cycles.push_back(Cycle {
            request,
            keep_alive: head.keep_alive(),
            expect_continue: head.expect_continue(),
            more_body: true,
            too_large,
            routed,
        });
        if too_large {
            return Some(Fed::TooLarge);
        }
        self.body_target = true;
        let body = BodyState::new(head.framing);
        let complete = body == BodyState::Done;
        self.parse = ParseState::Body(body);
        if complete {
            return self.message_complete_with(head.upgrade, head.keep_alive());
        }
        self.upgrade_pending = head.upgrade;
        self.keep_alive_pending = head.keep_alive();
        None
    }

    /// `on_message_complete` of the cycle being parsed.
    fn message_complete(&mut self) -> Option<Fed> {
        self.message_complete_with(self.upgrade_pending, self.keep_alive_pending)
    }

    fn message_complete_with(&mut self, upgrade: bool, keep_alive: bool) -> Option<Fed> {
        if self.body_target
            && let Some(cycle) = self.cycles.back_mut()
        {
            cycle.more_body = false;
        }
        self.parse = if upgrade {
            self.app
                .log
                .log(LogRecord::uvicorn_warning("Unsupported upgrade request."));
            ParseState::Upgraded
        } else if keep_alive {
            ParseState::Head
        } else {
            ParseState::Closed
        };
        None
    }

    /// Start the first cycle if nothing runs (`_start_asgi_task`), and the handler of a
    /// cycle that waited for its body.
    ///
    /// uvicorn starts the task of a cycle when it parses its head, so a cycle parsed in
    /// the chunk that ends the connection (a 400 later in the chunk, a WebSocket answer)
    /// still runs, without `100 Continue`, and its answer goes nowhere.
    async fn start(&mut self, writer: &mut OwnedWriteHalf) {
        if self.running.is_some() {
            return;
        }
        let Some(cycle) = self.cycles.front_mut() else {
            return;
        };
        if cycle.too_large {
            if self.config.access_log {
                self.app
                    .log
                    .log(LogRecord::uvicorn_access(&access_line(&cycle.request, 413)));
            }
            self.refuse(writer, 413, "Content Too Large").await;
            self.closing = true;
            return;
        }
        let reads_body = self.app.reads_body(&cycle.routed);
        if reads_body && std::mem::take(&mut cycle.expect_continue) && !self.closing {
            // `receive`: the first read of the body.
            let _ = writer.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await;
        }
        if reads_body && cycle.more_body {
            return;
        }
        let routed = cycle.routed.clone();
        // Keep only the scope for the access line. An unread body still controls
        // flow until the response is sent.
        let body = std::mem::take(&mut cycle.request.body);
        let mut request = cycle.request.clone();
        if reads_body {
            request.body = body;
        } else {
            cycle.request.body = body;
        }
        let app = Arc::clone(&self.app);
        self.running = Some(Box::pin(async move { app.answer(routed, request).await }));
    }

    /// Send the answer of the first cycle (`RequestResponseCycle.send`) and go on with the
    /// next one (`on_response_complete`).
    async fn respond(&mut self, response: Response, writer: &mut OwnedWriteHalf) {
        let Some(cycle) = self.cycles.pop_front() else {
            return;
        };
        if self.cycles.is_empty() {
            // The answered cycle was the one being parsed: the rest of its body is dropped.
            self.body_target = false;
        }
        if self.config.access_log {
            self.app.log.log(LogRecord::uvicorn_access(&access_line(
                &cycle.request,
                response.status,
            )));
        }
        let mut keep_alive = cycle.keep_alive;
        let invalid_value = response.headers.iter().any(|(_, value)| {
            value
                .iter()
                .any(|&byte| matches!(byte, 0x00..=0x08 | 0x0a..=0x1f | 0x7f))
        });
        if invalid_value {
            // `RuntimeError("Invalid HTTP header value.")` in `send`: nothing is written,
            // `run_asgi` logs it and closes the connection.
            self.app.log.log(LogRecord::uvicorn_error(
                "Exception in ASGI application\n",
                "RuntimeError",
                "Invalid HTTP header value.",
            ));
            self.closing = true;
            return;
        }
        let mut out = status::status_line(response.status);
        let mut has_close = false;
        let mut length = false;
        let mut chunked = false;
        let mut fields: Vec<(Vec<u8>, Vec<u8>)> = default_headers(&self.config);
        fields.extend(
            response
                .headers
                .iter()
                .map(|(name, value)| (name.as_bytes().to_ascii_lowercase(), value.clone())),
        );
        for (name, value) in &fields {
            if name == b"content-length" && !length && !chunked {
                length = true;
            } else if name == b"transfer-encoding" && value.eq_ignore_ascii_case(b"chunked") {
                chunked = true;
            } else if name == b"connection"
                && value
                    .split(|&byte| byte == b',')
                    .any(|token| token.trim_ascii().eq_ignore_ascii_case(b"close"))
            {
                keep_alive = false;
                has_close = true;
            }
            out.extend_from_slice(name);
            out.extend_from_slice(b": ");
            out.extend_from_slice(value);
            out.extend_from_slice(b"\r\n");
        }
        if !keep_alive && !has_close {
            out.extend_from_slice(b"connection: close\r\n");
        }
        let head = cycle.request.method == "HEAD";
        if !length && !chunked && !head && response.status != 204 && response.status != 304 {
            chunked = true;
            out.extend_from_slice(b"transfer-encoding: chunked\r\n");
        }
        out.extend_from_slice(b"\r\n");
        if !head {
            if chunked {
                if !response.body.is_empty() {
                    out.extend_from_slice(format!("{:x}\r\n", response.body.len()).as_bytes());
                    out.extend_from_slice(&response.body);
                    out.extend_from_slice(b"\r\n");
                }
                out.extend_from_slice(b"0\r\n\r\n");
            } else {
                out.extend_from_slice(&response.body);
            }
        }
        if writer.write_all(&out).await.is_err() {
            self.closing = true;
            return;
        }
        if !keep_alive || response.close {
            self.closing = true;
            return;
        }
        if self.cycles.is_empty() {
            self.deadline = Some(Instant::now() + self.config.keep_alive);
        }
    }

    /// uvicorn's `send_400_response` and the matching 413 for a body over the limit.
    async fn refuse(&mut self, writer: &mut OwnedWriteHalf, status: u16, message: &str) {
        self.app.log.log(LogRecord::uvicorn_warning(message));
        let mut out = status::status_line(status);
        for (name, value) in default_headers(&self.config) {
            out.extend_from_slice(&name);
            out.extend_from_slice(b": ");
            out.extend_from_slice(&value);
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(b"content-type: text/plain; charset=utf-8\r\n");
        out.extend_from_slice(format!("content-length: {}\r\n", message.len()).as_bytes());
        out.extend_from_slice(b"connection: close\r\n\r\n");
        out.extend_from_slice(message.as_bytes());
        let _ = writer.write_all(&out).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use tokio::io::AsyncWriteExt;

    use super::{READ_SIZE, READ_START, ReadBuffer, http_date};

    #[tokio::test]
    async fn the_read_buffer_grows_only_while_bytes_wait() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let addr = listener.local_addr().unwrap_or_else(|e| panic!("{e}"));
        let mut client = tokio::net::TcpStream::connect(addr)
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        let (server, _) = listener.accept().await.unwrap_or_else(|e| panic!("{e}"));
        let (mut reader, _writer) = server.into_split();
        let mut buffer = ReadBuffer::new();
        assert_eq!(buffer.capacity(), READ_START);
        // 100 KiB that wait at once are one read, as with uvloop's buffer.
        client
            .write_all(&[b'a'; 100 * 1024])
            .await
            .unwrap_or_else(|e| panic!("{e}"));
        client.flush().await.unwrap_or_else(|e| panic!("{e}"));
        let mut total = 0;
        let mut largest = 0;
        while total < 100 * 1024 {
            let count = buffer
                .read(&mut reader)
                .await
                .unwrap_or_else(|e| panic!("{e}"));
            assert!(count > 0 && count <= READ_SIZE);
            largest = largest.max(count);
            total += count;
            buffer.release();
            assert_eq!(buffer.capacity(), READ_START);
        }
        assert!(largest > READ_START, "{largest}");
    }

    #[test]
    fn http_date_is_formatdate_usegmt() {
        // `email.utils.formatdate(t, usegmt=True)` of Python 3.13.
        let at = |seconds: u64| http_date(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(at(1_797_156_000), "Sun, 13 Dec 2026 10:00:00 GMT");
        assert_eq!(at(1_796_983_200), "Fri, 11 Dec 2026 10:00:00 GMT");
        assert_eq!(at(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
        assert_eq!(at(4_102_444_799), "Thu, 31 Dec 2099 23:59:59 GMT");
    }
}
