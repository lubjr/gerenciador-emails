//! SQLite storage, migrations and FTS5 search.
//!
//! The database file is encrypted with SQLCipher (Arq 8). The key is a
//! random 256-bit value made on the first start and kept in the Windows
//! credential vault.

mod cipher;
pub mod classifications;
pub mod first_organization;
pub mod lists;
pub mod local_rules;
mod migrations;
pub mod mirror;
pub mod queue;
mod vault;

/// The connection every function here takes, so callers need no SQLite
/// crate of their own.
pub use rusqlite::Connection;

pub use cipher::{CACHE_SIZE_KIB, DatabaseKey, StoreError, open};
pub use migrations::{SCHEMA_VERSION, migrate};
pub use vault::{KeyVault, database_path, delete_database, open_with_vault};
