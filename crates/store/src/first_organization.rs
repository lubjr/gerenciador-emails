//! The first organization: on first use, the inbox's emails of the last
//! days are read and sorted, with progress the person can follow and a
//! pause they control, while they keep using the mailbox (RF03, D16, D29).
//!
//! Each inbox page goes in with its classifications, their moves and the
//! progress in one transaction, so a crash never leaves an email sorted
//! without its move. An email whose triage could not finish stays pending
//! in the inbox for the next round.

use rusqlite::{Connection, OptionalExtension, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use triador_connector_api::DeltaCursor;

use crate::cipher::StoreError;
use crate::classifications::{Classified, Recorded, record_in};
use crate::mirror::{AccountId, Page, PageSummary, apply_changes_in, date_text};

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
/// `total` emails, at `started_at`. One that already started is left as it
/// is.
pub fn start(
    connection: &Connection,
    account: AccountId,
    since: OffsetDateTime,
    started_at: OffsetDateTime,
    total: u64,
) -> Result<Progress, StoreError> {
    let total = i64::try_from(total).map_err(|_| StoreError::BadSize)?;
    connection.execute(
        "INSERT INTO first_organization (account_id, since, state, done, total, started_at)
         VALUES (?1, ?2, 'running', 0, ?3, ?4)
         ON CONFLICT (account_id) DO NOTHING",
        params![account.0, date_text(since)?, total, date_text(started_at)?],
    )?;
    progress(connection, account)?.ok_or(StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
}

/// Whether the inbox belongs to the first organization right now: it is
/// running. The normal sync leaves the inbox alone meanwhile. A paused or
/// finished organization does not hold it (D29).
pub fn holds_the_inbox(connection: &Connection, account: AccountId) -> Result<bool, StoreError> {
    Ok(progress(connection, account)?
        .is_some_and(|progress| progress.state == OrganizationState::Running))
}

/// While the first organization has not finished, the date from which the
/// normal sync reads the inbox: when the organization started. The older
/// emails are the organization's to read. `None` once it finished, or when
/// it never started.
pub fn new_emails_since(
    connection: &Connection,
    account: AccountId,
) -> Result<Option<OffsetDateTime>, StoreError> {
    let started_at: Option<Option<String>> = connection
        .query_row(
            "SELECT started_at FROM first_organization
             WHERE account_id = ?1 AND state <> 'finished'",
            [account.0],
            |row| row.get(0),
        )
        .optional()?;
    started_at
        .flatten()
        .map(|date| OffsetDateTime::parse(&date, &Rfc3339).map_err(|_| StoreError::BadDate))
        .transpose()
}

/// Where the first organization stopped in the inbox's first delta read.
pub fn cursor(
    connection: &Connection,
    account: AccountId,
) -> Result<Option<DeltaCursor>, StoreError> {
    let cursor: Option<Option<String>> = connection
        .query_row(
            "SELECT cursor FROM first_organization WHERE account_id = ?1",
            [account.0],
            |row| row.get(0),
        )
        .optional()?;
    Ok(cursor.flatten().map(DeltaCursor::new))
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
///
/// Its cursor, at the end of the inbox's first delta read, becomes the
/// inbox's: the normal sync goes on from it, and the emails that arrived
/// during a pause, already in the database, come back as known ones.
pub fn finish(connection: &Connection, account: AccountId) -> Result<(), StoreError> {
    let transaction = connection.unchecked_transaction()?;
    transaction.execute(
        "INSERT INTO delta_state (folder_id, cursor)
         SELECT f.id, o.cursor FROM first_organization o
         JOIN folders f ON f.account_id = o.account_id AND f.role = 'inbox'
         WHERE o.account_id = ?1 AND o.state <> 'finished' AND o.cursor IS NOT NULL
         ON CONFLICT (folder_id) DO UPDATE SET cursor = excluded.cursor",
        [account.0],
    )?;
    transaction.execute(
        "UPDATE first_organization
         SET state = 'finished', total = max(done, total), done = max(done, total), cursor = NULL
         WHERE account_id = ?1",
        [account.0],
    )?;
    transaction.commit()?;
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
/// transaction: the page, the organization's cursor, the classifications
/// of its emails with the moves they call for (M3-12), and the progress,
/// which grows by the emails added. An email of the page left out of
/// `classified` waits in the inbox for the triage.
pub fn save_page(
    connection: &mut Connection,
    account: AccountId,
    page: &Page,
    classified: &[Classified],
    now: OffsetDateTime,
) -> Result<(PageSummary, Recorded), StoreError> {
    let transaction = connection.transaction()?;
    let (_, summary) = apply_changes_in(&transaction, account, page)?;
    let recorded = record_in(&transaction, account, classified, now)?;
    // The organization keeps its own cursor: the inbox's is the normal
    // sync's while the organization is paused.
    transaction.execute(
        "UPDATE first_organization
         SET done = done + ?2, total = max(total, done + ?2), cursor = ?3
         WHERE account_id = ?1",
        params![account.0, summary.added, page.cursor.as_str()],
    )?;
    transaction.commit()?;
    Ok((summary, recorded))
}

#[cfg(test)]
mod tests;
