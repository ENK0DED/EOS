//! The database of EOS: `akkudoktoreos/core/databaseabc.py` and
//! `akkudoktoreos/core/database.py`, with SQLite persistence or disabled storage.
//!
//! The rules of the port are in `rust/PORTING.md`, section `eos-database`.

pub mod backend;
pub mod compression;
pub mod database;
pub mod error;
pub mod pickle;
pub mod records;
pub mod settings;
pub mod sqlite3;
pub mod sqlitedb;
pub mod timestamp;
