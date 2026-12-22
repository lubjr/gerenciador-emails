//! Versioned migrations, run on every open of the app's database (Arq 8).
//!
//! Each migration is a SQL file in `crates/store/migrations`, numbered in
//! order. The database's `user_version` says how many have run. The pending
//! ones run in order inside one transaction, so a failure leaves the file as
//! it was. A migration that is already on `main` is never edited: a change
//! is a new migration after the last one.

use rusqlite::Connection;

use crate::cipher::StoreError;

/// The app's migrations, in order. Migration `n` takes the database from
/// version `n - 1` to version `n`.
pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_mirror.sql"),
    include_str!("../migrations/0002_paused_organization.sql"),
    include_str!("../migrations/0003_precedence.sql"),
    include_str!("../migrations/0004_sender_lists.sql"),
    include_str!("../migrations/0005_local_rules.sql"),
    include_str!("../migrations/0006_classifications.sql"),
    include_str!("../migrations/0007_code_leaves.sql"),
];

/// The schema version this build expects.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

/// Brings the database to the latest schema, running only the migrations it
/// has not run yet. Running it again changes nothing.
pub fn migrate(connection: &mut Connection) -> Result<(), StoreError> {
    apply(connection, MIGRATIONS)
}

/// Runs the migrations of `list` that the database has not run yet.
pub(crate) fn apply(connection: &mut Connection, list: &[&str]) -> Result<(), StoreError> {
    let current: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let latest = u32::try_from(list.len()).map_err(|_| StoreError::NewerSchema)?;
    if current > latest {
        // A newer app wrote this file. Running on it could lose data.
        return Err(StoreError::NewerSchema);
    }
    if current == latest {
        return Ok(());
    }
    let transaction = connection.transaction()?;
    for sql in &list[current as usize..] {
        transaction.execute_batch(sql)?;
    }
    transaction.pragma_update(None, "user_version", latest)?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests;
