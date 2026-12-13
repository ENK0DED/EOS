//! The heat-pump performance maps of `akkudoktoreos/devices/heatpump.py`, ported by hand
//! on `eos-pydantic` and `eos-coremodel`.
//!
//! Reference: Akkudoktor-EOS on Python 3.13.13 with pydantic 2.14.4. Every item names the
//! Python object it reproduces; `rust/PORTING.md` (section `eos-heatpump`) lists the rules,
//! the golden case that proves each and what is left out.
//!
//! - [`heatpump`][]: the module: its models (declared on `eos-pydantic` and read into typed
//!   structs), the functions and the catalog.
//! - [`error`][]: the exceptions of the reference.

pub mod error;
pub mod heatpump;
