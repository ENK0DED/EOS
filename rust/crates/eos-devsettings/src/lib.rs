//! The settings models of the devices of EOS (`akkudoktoreos/devices/settings`), ported by
//! hand onto `eos-pydantic`.
//!
//! The models are what a user writes into the configuration file. Each is declared one call
//! per line of its Python class (fields, defaults, constraints, `json_schema_extra`,
//! validators, computed fields), and the functions of the package (the resolution of the
//! settings into device parameters, measurement keys, the conversion of former settings)
//! are ported next to them, one module per Python module.
//!
//! What the reference reads from outside the package is an argument here: the profile
//! store (`devices/profile/profilestore.py:get_profile_store`, which needs the global
//! configuration, `get_config()`) is a [`profile::BatteryProfileStore`] or
//! [`profile::InverterProfileStore`] the caller hands to the constructor of the model class;
//! the measurements (`core/coreabc.py:get_measurement`) are a
//! [`devicemeasurement::MeasurementSource`]. [`profileadapter::EosProfileStore`] is the store
//! of `eos-profile` behind both store traits. Fields that wait for other packages of the port
//! (dates, time windows) are listed in `rust/PORTING.md` and at each declaration.
//!
//! Each model and enum is declared once per process: its constructor without arguments
//! returns the same class on every call, and the classes that nest it use that one, so an
//! instance made through one public function validates as a field of another (`eos-pydantic`
//! takes an instance of the field's class or of a subclass, as pydantic does; two
//! declarations of one Python class are two unrelated classes). The device settings classes
//! are subclasses of `DevicesBaseSettings` (`ModelBuilder::subclass_of`). The constructors that take a
//! store or a warning sink (`batteries_common_settings`, `inverter_common_settings`,
//! `heat_source_settings`) declare one class per service, kept in a registry keyed by the
//! identity of the `Arc` of the service: the same service returns the same class, distinct
//! services get distinct classes around the shared nested ones. The `_builder` functions
//! declare a new class on every call, for the subclasses.

pub mod batterymeasurement;
pub mod batteryresolution;
pub mod batterysettings;
pub mod common;
pub mod devicebasesettings;
pub mod devicemeasurement;
pub mod devicesabc;
pub mod error;
pub mod formersettings;
pub mod gridsettings;
pub mod heatpump;
pub mod heatsourcesettings;
pub mod homeappliancesettings;
pub mod invertermeasurement;
pub mod inverterresolution;
pub mod invertersettings;
pub mod numpyarray;
pub mod numpyprint;
pub mod numpysort;
pub mod profile;
pub mod profileadapter;
pub mod pyjson;
pub mod pyset;
pub mod sitetime;
