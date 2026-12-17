//! SQLite storage, migrations and FTS5 search.
//!
//! The database file is encrypted with SQLCipher (Arq 8). The key is a
//! random 256-bit value made at installation and kept in the Windows
//! credential vault; this crate only receives it.

mod cipher;

pub use cipher::{DatabaseKey, StoreError, open};
