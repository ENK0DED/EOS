//! One connection to a broker on its own thread, as paho's `loop_start` runs it.
//!
//! [`Client::publish`] hands a message over and returns at once. The thread connects, sends
//! the greeting, then the messages in the order they were handed over, at most
//! [`MAX_INFLIGHT`] of them without a confirmation. After a lost connection it connects
//! again with growing delays and sends the messages without a confirmation once more, marked
//! as repeated. A refused login ends it.

use std::collections::VecDeque;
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
    message: Message,
    delivery: Delivery,
    /// Sent on the current connection.
    sent: bool,
    /// Sent on a former connection.
    again: bool,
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
    fn next_id(&mut self) -> u16 {
        loop {
            self.last_id = self.last_id.checked_add(1).unwrap_or(1);
            if self.waiting.iter().all(|w| w.id != self.last_id) {
                return self.last_id;
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    outbox: Mutex<Outbox>,
    changed: Notify,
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
            let changed = self.changed.notified();
            if let Some(end) = self.closing() {
                return end;
            }
            changed.await;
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
    /// The thread or its event loop cannot be created.
    pub fn start(options: Options, timing: Timing, listener: Listener) -> std::io::Result<Self> {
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
        packet::check(&message)?;
        let delivery = Delivery::default();
        {
            let mut outbox = self.shared.outbox();
            if outbox.waiting.len() >= MAX_QUEUED {
                return Err(PublishError("Too many messages wait for the broker."));
            }
            let id = outbox.next_id();
            outbox.waiting.push_back(Waiting {
                id,
                message,
                delivery: delivery.clone(),
                sent: false,
                again: false,
            });
        }
        self.shared.changed.notify_one();
        Ok(delivery)
    }

    fn stop(&mut self) {
        let Some((thread, end)) = self.thread.take() else {
            return;
        };
        self.shared.outbox().closing = Some(Instant::now() + self.stop);
        self.shared.changed.notify_one();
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
        let hello = packet::connect(&self.options, self.protocol, &self.client_id);
        if !self.write(&mut stream, &hello).await {
            return LOST;
        }
        let mut buffer = Vec::new();
        let mut connected = false;
        let mut pinged = false;
        let (mut last_out, mut last_in) = (Instant::now(), Instant::now());
        loop {
            if let Some(end) = self.shared.closing() {
                if connected {
                    self.leave(&mut stream, end).await;
                }
                return End::Stopped;
            }
            if connected {
                let packets = self.due();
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
                    Ok(Some(Incoming::ConnAck(code))) if !connected => match self.answer(code) {
                        None => {
                            connected = true;
                            *delay = None;
                            self.greet();
                        }
                        Some(end) => return end,
                    },
                    Ok(Some(Incoming::PubAck(id))) => self.confirm(id),
                    Ok(Some(Incoming::PingResp)) => pinged = false,
                    Ok(Some(Incoming::Other)) if connected => {}
                    Ok(Some(_)) | Err(packet::Malformed) => {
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

    /// Tell the listener, and put the greeting before the messages that wait. A greeting of a
    /// former connection that was never confirmed is dropped for it.
    fn greet(&mut self) {
        (self.listener)(Event::Connected);
        let mut outbox = self.shared.outbox();
        outbox
            .waiting
            .retain(|waiting| waiting.message != self.options.greeting);
        let id = outbox.next_id();
        outbox.waiting.push_front(Waiting {
            id,
            message: self.options.greeting.clone(),
            delivery: Delivery::default(),
            sent: false,
            again: false,
        });
    }

    /// The messages that may be sent now, as bytes.
    fn due(&self) -> Vec<u8> {
        let mut outbox = self.shared.outbox();
        let mut packets = Vec::new();
        for waiting in outbox.waiting.iter_mut().take(MAX_INFLIGHT) {
            if !waiting.sent {
                packets.extend(packet::publish(&waiting.message, waiting.id, waiting.again));
                waiting.sent = true;
            }
        }
        packets
    }

    fn confirm(&self, id: u16) {
        let mut outbox = self.shared.outbox();
        if let Some(position) = outbox.waiting.iter().position(|w| w.sent && w.id == id)
            && let Some(waiting) = outbox.waiting.remove(position)
        {
            waiting.delivery.confirm();
        }
    }

    /// The connection is gone: what was sent without a confirmation is sent again.
    fn lost(&self) -> End {
        for waiting in &mut self.shared.outbox().waiting {
            if waiting.sent {
                (waiting.sent, waiting.again) = (false, true);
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

    /// Send what is left, the farewell and `DISCONNECT`, and wait until the broker closes.
    async fn leave(&self, stream: &mut TcpStream, end: Instant) {
        let mut packets = Vec::new();
        {
            let mut outbox = self.shared.outbox();
            for waiting in outbox.waiting.iter().filter(|waiting| !waiting.sent) {
                packets.extend(packet::publish(&waiting.message, waiting.id, waiting.again));
            }
            let id = outbox.next_id();
            packets.extend(packet::publish(&self.options.farewell, id, false));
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
