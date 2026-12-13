//! The database of EOS: `akkudoktoreos/core/databaseabc.py` and
//! `akkudoktoreos/core/database.py`, with the file formats of the reference (LMDB and
//! SQLite folders whose keys and values Python writes and reads).
//!
//! The rules of the port are in `rust/PORTING.md`, section `eos-database`.

pub mod backend;
pub mod compression;
pub mod database;
pub mod error;
pub mod lmdb;
pub mod lmdbdb;
pub mod pickle;
pub mod records;
pub mod settings;
pub mod sqlite3;
pub mod sqlitedb;
pub mod timestamp;
