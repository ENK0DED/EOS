//! The singleton registry and the caches of Akkudoktor-EOS.
//!
//! - [`coreabc`]: `src/akkudoktoreos/core/coreabc.py`, the singletons of the process
//!   (`SingletonMixin`), the accessors `get_config` ... `get_resource_registry` and the
//!   mixins, as one value ([`coreabc::Registry`]) that the crates of the classes register
//!   their constructors with.
//! - [`cache`]: `src/akkudoktoreos/core/cache.py`, the in-memory store of an energy
//!   management run; [`filestore`] its file store, [`cache_in_file`] its decorator of
//!   file-cached functions, [`digest`] the hashes of their keys, [`pickle`] what the
//!   decorator writes into the files.
//! - [`cachesettings`]: `src/akkudoktoreos/core/cachesettings.py`, `CacheCommonSettings`.
//! - [`pyfile`]: the Python file objects and folder rules the file store relies on.
//! - [`cachebox`]: the parts of cachebox 6.2.11 the store uses (`LRUCache`, `make_key`,
//!   the `cached` wrapper).
//! - [`log`]: what the reference writes to loguru, kept by the registry.
//!
//! The rules found while porting are in the section "The singleton registry and the
//! caches (`eos-cache`)" of `rust/PORTING.md`.

pub mod cache;
pub mod cache_in_file;
pub mod cachebox;
pub mod cachesettings;
pub mod coreabc;
pub mod digest;
pub mod filestore;
pub mod log;
pub mod pickle;
pub mod pyfile;
