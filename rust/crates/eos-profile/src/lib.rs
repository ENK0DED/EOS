//! The device profiles of EOS, ported by hand from `src/akkudoktoreos/devices/profile/`.
//!
//! Reference: commit `4b3ac88`, Python 3.13 with numpy 2.4.6 and pydantic 2.14.4. One module
//! per Python module:
//!
//! - [`profilecurve`]: one-dimensional curves (`profilecurve.py`).
//! - [`batteryprofileruntime`]: the compiled battery profile and the algorithms that build
//!   it (`batteryprofileruntime.py`).
//! - [`batteryprofile`]: the battery profile document models (`batteryprofile.py`).
//! - [`inverterprofile`]: the inverter profile, its documents and its compilation
//!   (`inverterprofile.py`).
//! - [`profilestore`]: profile kinds, the registry of profile types and the store of
//!   profile documents on disk (`profilestore.py`).
//!
//! Two support modules port what these use of the standard library: [`pyjson`]
//! (`json.dumps`, which the `model_dump_json` override of `core/pydantic.py` calls) and
//! [`pyos`] (`OSError` and its messages, `Path.read_text`, `Path.mkdir`, `tempfile.mkstemp`).
//!
//! The models are declared on `eos-pydantic`; a validated document is an
//! [`eos_pydantic::value::Value::Model`], and the typed views of [`batteryprofile`] and
//! [`inverterprofile`] read it for the algorithms.

pub mod batteryprofile;
pub mod batteryprofileruntime;
mod declare;
mod error;
pub mod inverterprofile;
pub mod profilecurve;
pub mod profilestore;
pub mod pyjson;
pub mod pyos;
pub mod ttlcache;

pub use error::Error;
