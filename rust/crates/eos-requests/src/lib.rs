//! Outgoing HTTP as the forecast providers, the adapters and `core/ems.py` of EOS use
//! it: `requests` 2.34.2 on urllib3 2.8.0 and `http.client` of CPython 3.13, and
//! `urllib.request` for the notification of `ems.py`.
//!
//! A provider port is a line-by-line translation of its Python call:
//! `requests.get(url, params=..., headers=..., timeout=...)` is
//! [`get`]`(&transport, url, &arguments)` and returns a [`Response`] with the
//! attributes and methods the call sites read, or the [`Error`] of the reference with
//! its class, its `isinstance` relations and its text. Where the reference's answer is
//! not ported, the error is of class [`error::Class::Unported`]. The rules, with the
//! golden case of each, are in `rust/PORTING.md` ("Outgoing HTTP (`eos-requests`)").

pub mod codecs;
mod decoders;
pub mod error;
pub mod fixtures;
pub mod headers;
pub mod inflate;
pub mod prepare;
pub mod response;
pub mod session;
mod tls;
pub mod url;
pub mod urllib;
pub mod websocket;
mod wire;

pub use error::{Class, Error, Result};
pub use fixtures::{Fixture, FixtureAnswer, Fixtures};
pub use headers::Headers;
pub use prepare::{Arguments, ParamValue, Params, PreparedRequest, prepare_request};
pub use response::Response;
pub use session::{Body, Network, Reply, Transport, get, post, request};
pub use urllib::{UrlRequest, UrlResponse, urlopen};
pub use websocket::WebSocket;
pub use wire::{MAX_ANSWER_BYTES, MAX_ANSWER_TIME, Pools, Seconds, Timeout, bytes_repr};
