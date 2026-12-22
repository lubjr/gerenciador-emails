//! The first organization: on first use, the inbox's emails of the last
//! days are read and sorted, with progress the person can follow and a
//! pause they control, while they keep using the mailbox (RF03, D16, D29).
//!
//! Each inbox page goes in with its moves and the progress in one
//! transaction, so a crash never leaves an email read but not sorted.

use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use triador_connector_api::MessageId;

use crate::cipher::StoreError;
use crate::mirror::{AccountId, FolderRole, Page, PageSummary, apply_page_in, date_text};
use crate::queue::enqueue_move_in;

/// Where the first organization stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrganizationState {
    /// Reading and sorting the inbox.
    Running,
    /// Stopped by the person after the page in progress.
    Paused,
    /// Done: the inbox is synced like any other folder.
    Finished,
}

impl OrganizationState {
    const fn code(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Finished => "finished",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Self::Running, Self::Paused, Self::Finished]
            .into_iter()
            .find(|state| state.code() == code)
    }
}

/// The first organization's progress.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The oldest arrival it sorts.
    pub since: OffsetDateTime,
    /// Where it stands.
    pub state: OrganizationState,
    /// Emails read and sorted so far. It only grows.
    pub done: u64,
    /// Emails expected. It grows if more arrive than were counted, and
    /// equals `done` once finished.
    pub total: u64,
}

/// The progress of `account`, if its first organization started.
pub fn progress(
    connection: &Connection,
    account: AccountId,
) -> Result<Option<Progress>, StoreError> {
    let row: Option<(String, String, i64, i64)> = connection
        .query_row(
            "SELECT since, state, done, total FROM first_organization WHERE account_id = ?1",
            [account.0],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(since, state, done, total)| {
        Ok(Progress {
            since: OffsetDateTime::parse(&since, &Rfc3339).map_err(|_| StoreError::BadDate)?,
            state: OrganizationState::from_code(&state)
                .ok_or(StoreError::Sqlite(rusqlite::Error::InvalidQuery))?,
            done: u64::try_from(done).unwrap_or(0),
            total: u64::try_from(total).unwrap_or(0),
        })
    })
    .transpose()
}

/// Starts the first organization of `account` from `since`, expecting
/// `total` emails. One that already started is left as it is.
pub fn start(
    connection: &Connection,
    account: AccountId,
    since: OffsetDateTime,
    total: u64,
) -> Result<Progress, StoreError> {
    let total = i64::try_from(total).map_err(|_| StoreError::BadSize)?;
    connection.execute(
        "INSERT INTO first_organization (account_id, since, state, done, total)
         VALUES (?1, ?2, 'running', 0, ?3)
         ON CONFLICT (account_id) DO NOTHING",
        params![account.0, date_text(since)?, total],
    )?;
    progress(connection, account)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

/// Whether the inbox still belongs to the first organization: it started
/// and has not finished. The normal sync leaves the inbox alone until then.
pub fn holds_the_inbox(connection: &Connection, account: AccountId) -> Result<bool, StoreError> {
    Ok(progress(connection, account)?
        .is_some_and(|progress| progress.state != OrganizationState::Finished))
}

/// Pauses a running first organization after the page in progress.
pub fn pause(connection: &Connection, account: AccountId) -> Result<(), StoreError> {
    set_state(
        connection,
        account,
        OrganizationState::Running,
        OrganizationState::Paused,
    )
}

/// Resumes a paused first organization from where it stopped.
pub fn resume(connection: &Connection, account: AccountId) -> Result<(), StoreError> {
    set_state(
        connection,
        account,
        OrganizationState::Paused,
        OrganizationState::Running,
    )
}

/// Marks the first organization finished, with the progress at its total.
pub fn finish(connection: &Connection, account: AccountId) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE first_organization
         SET state = 'finished', total = max(done, total), done = max(done, total)
         WHERE account_id = ?1",
        [account.0],
    )?;
    Ok(())
}

fn set_state(
    connection: &Connection,
    account: AccountId,
    from: OrganizationState,
    to: OrganizationState,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE first_organization SET state = ?3 WHERE account_id = ?1 AND state = ?2",
        params![account.0, from.code(), to.code()],
    )?;
    Ok(())
}

/// Writes one inbox page of the first organization in a single
/// transaction: the page and its cursor, a move for each email the sorting
/// sends elsewhere, and the progress, which grows by the emails added.
pub fn save_page(
    connection: &mut Connection,
    account: AccountId,
    page: &Page,
    moves: &[(MessageId, FolderRole)],
    now: OffsetDateTime,
) -> Result<PageSummary, StoreError> {
    let transaction = connection.transaction()?;
    let summary = apply_page_in(&transaction, account, page)?;
    for (email, role) in moves {
        enqueue_move_in(&transaction, account, email, *role, now)?;
    }
    transaction.execute(
        "UPDATE first_organization
         SET done = done + ?2, total = max(total, done + ?2)
         WHERE account_id = ?1",
        params![account.0, summary.added],
    )?;
    transaction.commit()?;
    Ok(summary)
}

#[cfg(test)]
mod tests;
