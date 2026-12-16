//! The HTTP layer of the EOS server, below the handlers: uvicorn 0.54 (httptools), Starlette
//! 1.7 and FastAPI 0.162 as `akkudoktoreos.server.eos` uses them, `server/rest/error.py`,
//! the retention manager, the command line and the container health check.
//!
//! See `rust/PORTING.md`, "The HTTP layer (`eos-http`)", for the rules and the cases that
//! prove them.

pub mod app;
pub mod body;
pub mod cli;
mod compression;
pub mod dashboard;
pub mod docs;
pub mod encode;
pub mod eosredirect;
pub mod eosroutes;
pub mod exchange;
pub mod healthcheck;
pub mod lifespan;
pub mod log;
pub mod params;
pub mod parity;
pub mod parse;
pub mod problem;
pub mod pyurl;
pub mod request;
pub mod response;
pub mod retention;
pub mod router;
pub mod status;
pub mod websocket;
pub mod wire;
