//! One connection to a broker on its own thread, as paho's `loop_start` runs it.
//!
//! [`Client::publish`] hands a message over and returns at once. The thread connects, sends
//! the greeting, then the messages in the order they were handed over, at most
//! [`MAX_INFLIGHT`] of them without a confirmation. After a lost connection it connects
//! again with growing delays and sends the messages without a confirmation once more, marked
//! as repeated. A refused login ends it. A stop sends no message that waits for a
//! confirmation of others, and the farewell only if it does not have to wait either.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};

use crate::packet::{self, Incoming, KEEP_ALIVE_S, Protocol};
use crate::{Connection, Delivery, Event, Listener, Message, Options, PublishError};

/// Messages sent without a confirmation yet (`max_inflight_messages` of paho).
pub const MAX_INFLIGHT: usize = 20;

/// Messages that wait. paho has no limit; a run hands over a few hundred at most, and none
/// while the broker is known to be unreachable.
const MAX_QUEUED: usize = 20_000;

/// The times of a connection; tests shorten them.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    /// For the TCP connection (`connect_timeout` of paho).
    pub connect: Duration,
    /// Without traffic until a ping, and until its answer is missing.
    pub keep_alive: Duration,
    /// Before the first new attempt; doubled for each further one.
    pub first_retry: Duration,
    /// The longest delay before a new attempt (`reconnect_delay_set(max_delay=30)`).
    pub last_retry: Duration,
    /// For an orderly end.
    pub stop: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(5),
            keep_alive: Duration::from_secs(KEEP_ALIVE_S.into()),
            first_retry: Duration::from_secs(1),
            last_retry: Duration::from_secs(30),
            stop: Duration::from_secs(2),
        }
    }
}

/// A message that has no confirmation yet.
struct Waiting {
    id: u16,
    packet: Vec<u8>,
    delivery: Delivery,
    /// Sent on the current connection.
    sent: bool,
    /// Told by the client itself after a login, not handed over.
    greeting: bool,
}

#[derive(Default)]
struct Outbox {
    waiting: VecDeque<Waiting>,
    last_id: u16,
    /// Set by `stop`: the moment the thread has to be gone.
    closing: Option<Instant>,
}

impl Outbox {
    /// An identifier no waiting message has (`_mid_generate` of paho: 1 to 65535).
    fn free_id(&self) -> u16 {
        let mut id = self.last_id;
        loop {
            id = id.checked_add(1).unwrap_or(1);
            if self.waiting.iter().all(|waiting| waiting.id != id) {
                return id;
            }
        }
    }

    /// Put a message behind the others.
    fn push(&mut self, message: &Message, greeting: bool) -> Result<Delivery, PublishError> {
        let id = self.free_id();
        let packet = packet::publish(message, id)?;
        self.last_id = id;
        let delivery = Delivery::default();
        self.waiting.push_back(Waiting {
            id,
            packet,
            delivery: delivery.clone(),
            sent: false,
            greeting,
        });
        Ok(delivery)
    }

    /// How many more messages may be sent before the next confirmation.
    fn window(&self) -> usize {
        MAX_INFLIGHT.saturating_sub(self.waiting.iter().filter(|w| w.sent).count())
    }

    /// The messages that may be sent now, as bytes.
    fn due(&mut self) -> Vec<u8> {
        let window = self.window();
        let mut packets = Vec::new();
        for waiting in self.waiting.iter_mut().filter(|w| !w.sent).take(window) {
            packets.extend(&waiting.packet);
            waiting.sent = true;
        }
        packets
    }
}

#[derive(Default)]
struct Shared {
    outbox: Mutex<Outbox>,
    /// A message waits, or `stop` was called.
    changed: Notify,
    /// `stop` was called. Its own signal: a wait for the stop during a write must not take
    /// the one of a message.
    closed: Notify,
}

impl Shared {
    fn outbox(&self) -> MutexGuard<'_, Outbox> {
        self.outbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn closing(&self) -> Option<Instant> {
        self.outbox().closing
    }

    /// Returns once `stop` was called.
    async fn stopped(&self) -> Instant {
        loop {
            let closed = self.closed.notified();
            if let Some(end) = self.closing() {
                return end;
            }
            closed.await;
        }
    }
}

/// A connection to a broker in the background.
pub struct Client {
    shared: Arc<Shared>,
    stop: Duration,
    thread: Option<(JoinHandle<()>, Receiver<()>)>,
}

impl Client {
    /// Start the network thread.
    ///
    /// # Errors
    ///
    /// A login, greeting or farewell MQTT cannot carry. The thread or its event loop cannot
    /// be created.
    pub fn start(options: Options, timing: Timing, listener: Listener) -> std::io::Result<Self> {
        packet::connect(&options, Protocol::V311, "")
            .and_then(|_| packet::publish(&options.greeting, 1))
            .and_then(|_| packet::publish(&options.farewell, 1))
            .map_err(|error| std::io::Error::new(ErrorKind::InvalidInput, error))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let shared = Arc::new(Shared::default());
        let (ended, end) = mpsc::channel();
        let state = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("mqtt".to_owned())
            .spawn(move || {
                let mut network = Network {
                    options,
                    timing,
                    listener,
                    shared: state,
                    protocol: Protocol::V311,
                    client_id: String::new(),
                };
                runtime.block_on(network.run());
                // A name lookup that still waits must not hold up the end.
                runtime.shutdown_background();
                let _ = ended.send(());
            })?;
        Ok(Self {
            shared,
            stop: timing.stop,
            thread: Some((thread, end)),
        })
    }
}

impl Connection for Client {
    fn publish(&self, message: Message) -> Result<Delivery, PublishError> {
        let delivery = {
            let mut outbox = self.shared.outbox();
            if outbox.waiting.len() >= MAX_QUEUED {
                return Err(PublishError("Too many messages wait for the broker."));
            }
            outbox.push(&message, false)?
        };
        self.shared.changed.notify_one();
        Ok(delivery)
    }

    fn stop(&mut self) {
        let Some((thread, end)) = self.thread.take() else {
            return;
        };
        self.shared.outbox().closing = Some(Instant::now() + self.stop);
        self.shared.changed.notify_one();
        self.shared.closed.notify_one();
        // The thread keeps the same limit; the margin is for its last steps.
        if end
            .recv_timeout(self.stop + Duration::from_millis(500))
            .is_ok()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

/// How a session with a broker ended.
enum End {
    /// `stop` was called.
    Stopped,
    /// Connect again at once, with another protocol or client identifier.
    Again,
    Refused(&'static str),
    Lost(&'static str),
}

const LOST: End = End::Lost("Unspecified error");

struct Network {
    options: Options,
    timing: Timing,
    listener: Listener,
    shared: Arc<Shared>,
    protocol: Protocol,
    client_id: String,
}

impl Network {
    /// `loop_forever` of paho with `retry_first_connection`.
    async fn run(&mut self) {
        let mut delay: Option<Duration> = None;
        loop {
            let connecting = timeout(
                self.timing.connect,
                TcpStream::connect((self.options.host.as_str(), self.options.port)),
            );
            let stream = tokio::select! {
                stream = connecting => stream,
                _ = self.shared.stopped() => return,
            };
            if let Ok(Ok(stream)) = stream {
                match self.session(stream, &mut delay).await {
                    End::Stopped => return,
                    End::Again => continue,
                    End::Refused(reason) => {
                        (self.listener)(Event::Refused(reason));
                        return;
                    }
                    End::Lost(reason) => (self.listener)(Event::Disconnected(reason)),
                }
            } else {
                (self.listener)(Event::Unreachable);
            }
            let next = delay.map_or(self.timing.first_retry, |last| {
                (last * 2).min(self.timing.last_retry)
            });
            delay = Some(next);
            tokio::select! {
                () = tokio::time::sleep(next) => {}
                _ = self.shared.stopped() => return,
            }
        }
    }

    /// One connection, from `CONNECT` to its end.
    async fn session(&mut self, mut stream: TcpStream, delay: &mut Option<Duration>) -> End {
        let _ = stream.set_nodelay(true);
        let Ok(hello) = packet::connect(&self.options, self.protocol, &self.client_id) else {
            return LOST; // checked by `Client::start`
        };
        if !self.write(&mut stream, &hello).await {
            return LOST;
        }
        let mut buffer = Vec::new();
        let mut connected = false;
        let mut greeting = Vec::new();
        let mut pinged = false;
        let (mut last_out, mut last_in) = (Instant::now(), Instant::now());
        loop {
            if let Some(end) = self.shared.closing() {
                if connected {
                    self.leave(&mut stream, greeting, end).await;
                }
                return End::Stopped;
            }
            if connected {
                let mut packets = std::mem::take(&mut greeting);
                packets.extend(self.shared.outbox().due());
                if !packets.is_empty() {
                    if !self.write(&mut stream, &packets).await {
                        return self.lost();
                    }
                    last_out = Instant::now();
                }
            }
            let quiet = last_out.min(last_in) + self.timing.keep_alive;
            let mut chunk = [0; 1024];
            tokio::select! {
                read = stream.read(&mut chunk) => match read {
                    Ok(count) if count > 0 => {
                        buffer.extend(&chunk[..count]);
                        last_in = Instant::now();
                    }
                    _ => return self.lost(),
                },
                () = self.shared.changed.notified() => {}
                () = sleep_until(quiet) => {
                    // `_check_keepalive`
                    if !connected || pinged {
                        self.lost();
                        return End::Lost("Keep alive timeout");
                    }
                    if !self.write(&mut stream, &packet::PINGREQ).await {
                        return self.lost();
                    }
                    pinged = true;
                    (last_out, last_in) = (Instant::now(), Instant::now());
                }
            }
            loop {
                match packet::take(&mut buffer) {
                    Ok(None) => break,
                    Ok(Some(Incoming::ConnAck(code))) => match self.answer(code) {
                        None => {
                            connected = true;
                            *delay = None;
                            greeting.extend(self.greet());
                        }
                        Some(end) => {
                            self.lost();
                            return end;
                        }
                    },
                    Ok(Some(Incoming::PubAck(id))) => self.confirm(id),
                    Ok(Some(Incoming::PingResp)) => pinged = false,
                    Ok(Some(Incoming::Other)) => {}
                    Err(packet::Malformed) => {
                        self.lost();
                        return End::Lost("Protocol error");
                    }
                }
            }
        }
    }

    /// `_handle_connack`: `None` for an accepted login.
    fn answer(&mut self, code: u8) -> Option<End> {
        match code {
            0 => None,
            1 if self.protocol == Protocol::V311 => {
                self.protocol = Protocol::V31;
                Some(End::Again)
            }
            2 if self.protocol == Protocol::V311 && self.client_id.is_empty() => {
                match random_id() {
                    Some(id) => {
                        self.client_id = id;
                        Some(End::Again)
                    }
                    None => Some(End::Refused(packet::refusal(code))),
                }
            }
            _ => Some(End::Refused(packet::refusal(code))),
        }
    }

    /// Tell the listener and queue the greeting: its packet, which goes out before the
    /// messages that wait. A greeting of a former connection without a confirmation stays
    /// among them, as paho repeats it.
    fn greet(&mut self) -> Vec<u8> {
        (self.listener)(Event::Connected);
        let mut outbox = self.shared.outbox();
        // The queue has a limit also if no connection lasts until a confirmation.
        if outbox.waiting.len() >= MAX_QUEUED
            && let Some(oldest) = outbox.waiting.iter().position(|w| w.greeting)
        {
            outbox.waiting.remove(oldest);
        }
        let window = outbox.window();
        let _ = outbox.push(&self.options.greeting, true); // checked by `Client::start`
        match outbox.waiting.back_mut() {
            Some(waiting) if waiting.greeting && window > 0 => {
                waiting.sent = true;
                waiting.packet.clone()
            }
            _ => vec![],
        }
    }

    /// `_handle_pubackcomp`: a confirmation of an unknown message is ignored.
    fn confirm(&self, id: u16) {
        let mut outbox = self.shared.outbox();
        if let Some(position) = outbox.waiting.iter().position(|w| w.id == id)
            && let Some(waiting) = outbox.waiting.remove(position)
        {
            waiting.delivery.confirm();
        }
    }

    /// The connection is gone: what was sent without a confirmation is sent again.
    fn lost(&self) -> End {
        for waiting in &mut self.shared.outbox().waiting {
            if waiting.sent {
                waiting.sent = false;
                packet::repeat(&mut waiting.packet);
            }
        }
        LOST
    }

    /// Write within the keep-alive time: a broker that takes nothing any more is lost. After
    /// `stop` the packets that were started may still go out until its limit.
    async fn write(&self, stream: &mut TcpStream, bytes: &[u8]) -> bool {
        let mut writing = std::pin::pin!(timeout(self.timing.keep_alive, stream.write_all(bytes)));
        let written = tokio::select! {
            written = &mut writing => written,
            end = self.shared.stopped() => match timeout_at(end, writing).await {
                Ok(written) => written,
                Err(_) => return false,
            },
        };
        matches!(written, Ok(Ok(())))
    }

    /// Send what may go out without a further confirmation, the farewell as the last one,
    /// then `DISCONNECT`, and wait until the broker closes. As with paho, neither a message
    /// behind [`MAX_INFLIGHT`] others is sent, which would be outdated, nor the farewell
    /// behind them: the broker then keeps the greeting.
    async fn leave(&self, stream: &mut TcpStream, mut packets: Vec<u8>, end: Instant) {
        {
            let mut outbox = self.shared.outbox();
            let _ = outbox.push(&self.options.farewell, false); // checked by `Client::start`
            packets.extend(outbox.due());
        }
        packets.extend(packet::DISCONNECT);
        let _ = timeout_at(end, async {
            stream.write_all(&packets).await?;
            stream.shutdown().await?;
            // Unread confirmations at the close would reset the connection, and with it
            // drop what the broker has not read yet.
            let mut chunk = [0; 1024];
            while stream.read(&mut chunk).await? > 0 {}
            std::io::Result::Ok(())
        })
        .await;
    }
}

/// A client identifier of 22 letters and digits (`_base62(uuid4().int, padding=22)`).
fn random_id() -> Option<String> {
    const DIGITS: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut bytes = [0; 22];
    getrandom::fill(&mut bytes).ok()?;
    Some(
        bytes
            .iter()
            .map(|byte| char::from(DIGITS[usize::from(*byte) % DIGITS.len()]))
            .collect(),
    )
}
