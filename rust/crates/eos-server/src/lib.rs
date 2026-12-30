//! The REST server of EOS (`src/akkudoktoreos/server`), ported to Rust.
//!
//! - [`secrets`]: `server/rest/secrets.py`, which keeps the secrets of the configuration
//!   out of REST responses and keeps masked values out of updates.
//!
//! The rules of the port and the golden cases that prove them are in `rust/PORTING.md`.

pub mod admin;
mod checkpoint;
pub mod configrest;
pub mod error;
pub mod home;
pub mod installation;
pub mod launch;
mod lifecycle;
pub mod location;
mod mdns;
pub mod monitor;
mod runtime;
pub mod secrets;
pub mod services;
pub mod startup;
mod watchdog;
pub mod worker;

pub use error::Error;
