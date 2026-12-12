//! pydantic-settings as EOS uses it, and the settings logic of EOS, ported by hand.
//!
//! Reference: pydantic-settings 2.16.3 (MIT, see `NOTICE`) on top of the pydantic of
//! `eos-pydantic`, on Python 3.13.13, and `src/akkudoktoreos/config/config.py`. The
//! environment, the working directory and the files are inputs: nothing here reads the
//! environment of the process.
//!
//! - [`settings`]: `BaseSettings(...)`: the sources, their merge in priority order, the
//!   validation.
//! - [`config`][]: `SettingsConfigDict`.
//! - [`base`]: `InitSettingsSource`, `DefaultSettingsSource` and `deep_update`.
//! - [`env`](mod@env): `EnvSettingsSource`.
//! - [`json`][]: `JsonConfigSettingsSource`.
//! - [`codecs`]: the codec lookup of `open(..., encoding=name)`.
//! - [`utils`]: the helpers of `sources/utils.py` and `utils.py`.
//! - [`exceptions`]: `SettingsError` and the exceptions the sources raise.
//! - [`fs`]: `Path.exists`, `is_file` and `is_dir` of pathlib, and the `OSError` of a
//!   failed system call.
//! - [`deep`]: copy, comparison, drop and merge of values at any depth, without recursion.
//! - [`eosconfig`]: the pure parts of `config.py`, with `former_planning_values` of
//!   `optimization/optimization.py`.
//! - [`pyjson`]: `json.loads` of CPython.
//! - [`pyset`]: the order of a CPython `set` of `str`.

pub mod base;
pub mod codecs;
pub mod config;
pub mod deep;
pub mod env;
pub mod eosconfig;
pub mod exceptions;
pub mod fs;
pub mod json;
pub mod pyjson;
pub mod pyset;
pub mod settings;
pub mod utils;
