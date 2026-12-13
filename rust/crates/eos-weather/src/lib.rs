//! Weather providers of `akkudoktoreos.prediction`. Pass a sequence built with
//! [`weatherabc::record_class`] and a registry with its cache path configured.

mod page;
mod request;
pub mod weather;
pub mod weatherabc;
pub mod weatherbrightsky;
pub mod weatherclearoutside;
pub mod weatheropenmeteo;
