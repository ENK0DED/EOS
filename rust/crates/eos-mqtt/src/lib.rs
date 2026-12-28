//! The MQTT client of the MQTT adapter (`akkudoktoreos/adapter/mqtt.py`).
//!
//! The reference uses paho-mqtt 2.2.0. This crate has the part of it the adapter needs, with
//! the same behavior on the wire: MQTT 3.1.1 without TLS, a clean session, a last will, and
//! retained messages with QoS 1 that wait for the first connection and are sent again after
//! a lost one. Subscriptions, other QoS levels and MQTT 5 are left out.
//!
//! - [`packet`]: the packets as bytes,
//! - [`client`]: the connection on its own thread,
//! - [`Connect`] and [`Connection`]: what the adapter uses, so that a test can stand in for
//!   the network ([`Network`] is the real one, [`Unreachable`] never connects).

pub mod client;
pub mod packet;

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub use client::{Client, Timing};

/// A message with QoS 1 that the broker retains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The topic, without wildcards.
    pub topic: String,
    /// The payload.
    pub payload: String,
}

/// The broker and the messages of a connection.
#[derive(Clone, PartialEq, Eq)]
pub struct Options {
    /// Host name (ASCII) or IP address.
    pub host: String,
    /// TCP port.
    pub port: u16,
    /// User name and optional password.
    pub login: Option<(String, Option<String>)>,
    /// Published first after each accepted login.
    pub greeting: Message,
    /// The last will. Also published before an orderly end, after which a broker does not
    /// send the last will.
    pub farewell: Message,
}

impl fmt::Debug for Options {
    /// Without the login.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("login", &self.login.as_ref().map(|_| "<hidden>"))
            .field("greeting", &self.greeting)
            .field("farewell", &self.farewell)
            .finish()
    }
}

/// What happened to a connection, told on its network thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// The broker accepted the login.
    Connected,
    /// The broker refused the login. The client does not try again.
    Refused(&'static str),
    /// The connection was lost. The client connects again in the background.
    Disconnected(&'static str),
    /// No connection could be established. The client tries again in the background.
    Unreachable,
}

/// Called on the network thread for each [`Event`]. It must not wait.
pub type Listener = Box<dyn FnMut(Event) + Send>;

/// Whether the broker confirmed a message.
#[derive(Clone, Debug, Default)]
pub struct Delivery(Arc<AtomicBool>);

impl Delivery {
    /// The broker has the message.
    #[must_use]
    pub fn is_confirmed(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Note the confirmation of the broker.
    pub fn confirm(&self) {
        self.0.store(true, Ordering::Release);
    }
}

/// A message that was not taken over, with the text of paho's `ValueError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PublishError(pub &'static str);

impl fmt::Display for PublishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for PublishError {}

/// An open connection. Dropping it ends it like [`Connection::stop`].
pub trait Connection: Send {
    /// Hand over a message. It is sent in the background, in order.
    ///
    /// # Errors
    ///
    /// A topic with a wildcard, a topic or payload beyond the limits of MQTT, a full queue.
    fn publish(&self, message: Message) -> Result<Delivery, PublishError>;

    /// Publish the farewell, disconnect and end the network thread, within a time limit.
    fn stop(&mut self);
}

/// Opens connections and tells the time.
pub trait Connect: Send + Sync {
    /// Connect in the background; does not wait for the broker.
    ///
    /// # Errors
    ///
    /// The network thread cannot be started.
    fn connect(&self, options: Options, listener: Listener)
    -> std::io::Result<Box<dyn Connection>>;

    /// The time since a fixed moment (`time.monotonic()`).
    fn monotonic(&self) -> Duration;
}

/// The real network, with the times of [`Timing::default`].
#[derive(Clone, Copy, Debug)]
pub struct Network {
    started: Instant,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            started: Instant::now(),
        }
    }
}

impl Connect for Network {
    fn connect(
        &self,
        options: Options,
        listener: Listener,
    ) -> std::io::Result<Box<dyn Connection>> {
        Ok(Box::new(Client::start(
            options,
            Timing::default(),
            listener,
        )?))
    }

    fn monotonic(&self) -> Duration {
        self.started.elapsed()
    }
}

/// No network: every connection attempt fails at once and no message is delivered.
#[derive(Clone, Copy, Debug, Default)]
pub struct Unreachable(Network);

impl Connect for Unreachable {
    fn connect(
        &self,
        _options: Options,
        mut listener: Listener,
    ) -> std::io::Result<Box<dyn Connection>> {
        listener(Event::Unreachable);
        Ok(Box::new(NotConnected))
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }
}

struct NotConnected;

impl Connection for NotConnected {
    fn publish(&self, _message: Message) -> Result<Delivery, PublishError> {
        Ok(Delivery::default())
    }

    fn stop(&mut self) {}
}
