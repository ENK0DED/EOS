//! The configuration of Akkudoktor-EOS, ported by hand: `config/config.py` (`GeneralSettings`,
//! `SettingsEOS`, `SettingsEOSDefaults`, `ConfigEOS`), `config/configmigrate.py` and the
//! section `devices` (`devices/devices.py:DevicesCommonSettings`), composed from the section
//! models of `eos-commonsettings`, `eos-providersettings` and `eos-devsettings` on the sources
//! of `eos-settings`.
//!
//! Reference: Akkudoktor-EOS on Python 3.13.13 with pydantic 2.14.4 and pydantic-settings
//! 2.16.3. `ConfigEOS` is a singleton in Python; here it is an ordinary value
//! ([`config::ConfigEos`]) that its owner passes on. `rust/PORTING.md` (section
//! `eos-config`) lists what is ported, what is not and what differs.
//!
//! - [`classes`][]: the settings classes and their dependencies.
//! - [`general`][]: `GeneralSettings` and the [`general::Context`] its fields read.
//! - [`devices`][]: `DevicesCommonSettings`.
//! - [`waiting`][]: compatibility constructors for the cache, database and thermal sections.
//! - [`configmigrate`][]: the migration of old configuration files.
//! - [`config`][]: `ConfigEOS`.
//! - [`groups`][]: the groups of settings that are replaced as a whole at runtime.
//! - [`readiness`][]: what the configuration still needs (`config/readiness.py`).
//! - [`secretnames`][]: which settings are secrets.
//! - [`base`][]: helpers.

pub mod base;
pub mod classes;
pub mod config;
pub mod configmigrate;
pub mod devices;
pub mod error;
pub mod general;
pub mod groups;
mod live;
pub mod measurement;
pub mod readiness;
pub mod secretnames;
pub mod waiting;
