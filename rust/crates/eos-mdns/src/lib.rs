//! Announcement of the server via mDNS/DNS-SD (`akkudoktoreos/server/mdns.py`).
//!
//! Clients such as Home Assistant find the service type `_akkudoktor-eos._tcp.local.` on the
//! local network without a configured address. The announcement is a convenience: a failure is
//! logged and never stops the server.
//!
//! The reference uses zeroconf 0.154.1. This crate has the part of it a single announced
//! service needs, with the same packets and answers:
//!
//! - [`announcement`]: when to announce, change and withdraw the service,
//! - [`host`]: the addresses to announce, the names, and the instance identifier,
//! - [`network`]: the sockets, the search for a free name and the timing of packets,
//! - `responder`, `packet`, `record`: the answers and their bytes, without a socket.
//!
//! Browsing for services, the cache of the records of other hosts and other record types are
//! left out.

pub mod announcement;
pub mod host;
pub mod network;
mod packet;
mod record;
mod responder;
#[cfg(test)]
mod tests;

pub use announcement::{Announcement, Log, Message, Settings, Severity};
pub use network::{Interfaces, Network, Sockets, Versions};
pub use record::Service;

/// `SERVICE_TYPE`: the DNS-SD service type of the server.
pub const SERVICE_TYPE: &str = "_akkudoktor-eos._tcp.local.";
