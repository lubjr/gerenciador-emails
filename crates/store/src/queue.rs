//! The operation queue: the app moves an email at once, in the folder it
//! shows, and the provider later, so nothing waits on the network and
//! nothing is lost if the app closes in the middle (Arq 5.4, 14 P6).
//!
//! An operation is written with the folder it leaves and the one it goes
//! to. Once the provider has the email in the new folder, the operation is
//! marked done, so the next delta does not take the move for the person's
//! own (RF05, in M6). Nothing here logs.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use time::OffsetDateTime;
use triador_connector_api::{FolderId, MessageId};

use crate::cipher::StoreError;
use crate::mirror::{AccountId, FolderRole, date_text};

/// An operation in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OperationId(i64);

/// Where the provider last said the email of a pending move is, after the
/// delta: what the executor does next depends on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderPlace {
    /// Still in the folder the move leaves: send the move.
    Origin,
    /// Already in the folder the move goes to, as when the app closed
    /// after the provider moved it and before it was marked done.
    Destination,
    /// In another followed folder: the person moved it in Outlook first,
    /// so their move wins (P6).
    Elsewhere,
    /// Out of the followed folders, and the delta has not said where it
    /// went: the provider's move may have been seen leaving before it was
    /// seen arriving, or the person may have moved it. Ask the provider.
    Unknown,
}

/// The oldest pending move, as the executor needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMove {
    /// The operation.
    pub id: OperationId,
    /// The email at the provider.
    pub email: MessageId,
    /// The provider's ID of the folder it goes to.
    pub destination: FolderId,
    /// The provider's ID of the folder it leaves.
    pub origin: FolderId,
    /// Where the provider last said the email is.
    pub place: ProviderPlace,
}

/// Queues a move of `email` to the folder with `role`, and shows it there
/// at once, in one transaction. Answers `None` when the app already shows
/// it there.
///
/// The move leaves the folder the app shows now. Moves of the same email
/// queued one after the other run in order, each from where the one before
/// left it.
pub fn enqueue_move(
    connection: &mut Connection,
    account: AccountId,
    email: &MessageId,
    role: FolderRole,
    now: OffsetDateTime,
) -> Result<Option<OperationId>, StoreError> {
    let transaction = connection.transaction()?;
    let queued = enqueue_move_in(&transaction, account, email, role, now)?;
    transaction.commit()?;
    Ok(queued)
}

/// [`enqueue_move`] inside a transaction the caller commits.
pub(crate) fn enqueue_move_in(
    transaction: &Transaction<'_>,
    account: AccountId,
    email: &MessageId,
    role: FolderRole,
    now: OffsetDateTime,
) -> Result<Option<OperationId>, StoreError> {
    let to: i64 = transaction
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = ?2",
            params![account.0, role.code()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::UnknownFolder)?;
    let (row, shown): (i64, i64) = transaction
        .query_row(
            "SELECT id, shown_folder_id FROM emails
             WHERE account_id = ?1 AND provider_id = ?2 AND outside_tracked = 0",
            params![account.0, email.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(StoreError::UnknownEmail)?;
    if shown == to {
        return Ok(None);
    }
    transaction.execute(
        "INSERT INTO operations (email_id, kind, from_folder_id, to_folder_id, created_at)
         VALUES (?1, 'move', ?2, ?3, ?4)",
        params![row, shown, to, date_text(now)?],
    )?;
    let operation = transaction.last_insert_rowid();
    transaction.execute(
        "UPDATE emails SET shown_folder_id = ?2 WHERE id = ?1",
        params![row, to],
    )?;
    Ok(Some(OperationId(operation)))
}

/// The oldest pending move of `account`, if any.
pub fn next_pending(
    connection: &Connection,
    account: AccountId,
) -> Result<Option<PendingMove>, StoreError> {
    Ok(pending_moves(connection, account, 1)?.pop())
}

/// Up to `limit` pending moves of `account`, oldest first, each with where
/// the delta last saw its email. Two moves of one email both come, but the
/// later one's place is only right once the earlier one is done or
/// dropped, so a caller sends a batch with each email once.
pub fn pending_moves(
    connection: &Connection,
    account: AccountId,
    limit: u32,
) -> Result<Vec<PendingMove>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT o.id, e.provider_id, t.provider_id, o.from_folder_id, o.to_folder_id,
                e.outlook_folder_id, e.outside_tracked, f.provider_id
         FROM operations o
         JOIN emails e ON e.id = o.email_id
         JOIN folders t ON t.id = o.to_folder_id
         JOIN folders f ON f.id = o.from_folder_id
         WHERE e.account_id = ?1 AND o.state = 'pending'
         ORDER BY o.id LIMIT ?2",
    )?;
    let rows = statement.query_map(params![account.0, limit], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, i64>(5)?,
            row.get::<_, bool>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    rows.map(|row| {
        let (operation, email, destination, from, to, outlook, outside, origin) = row?;
        let place = if outside {
            ProviderPlace::Unknown
        } else if outlook == to {
            ProviderPlace::Destination
        } else if outlook == from {
            ProviderPlace::Origin
        } else {
            ProviderPlace::Elsewhere
        };
        Ok(PendingMove {
            id: OperationId(operation),
            email: MessageId::new(email),
            destination: FolderId::new(destination),
            origin: FolderId::new(origin),
            place,
        })
    })
    .collect()
}

/// The provider has the email in the move's folder: the move is marked
/// done by the app, and the provider's folder of the email is that one, so
/// the next move of the same email starts from there.
pub fn finish_move(
    connection: &mut Connection,
    operation: OperationId,
    now: OffsetDateTime,
) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute(
        "UPDATE emails SET outlook_folder_id =
             (SELECT to_folder_id FROM operations WHERE id = ?1)
         WHERE id = (SELECT email_id FROM operations WHERE id = ?1)",
        [operation.0],
    )?;
    transaction.execute(
        "UPDATE operations SET state = 'done', finished_at = ?2
         WHERE id = ?1 AND state = 'pending'",
        params![operation.0, date_text(now)?],
    )?;
    transaction.commit()?;
    Ok(())
}

/// The move will not be sent: the person moved the email first, or it is
/// gone. The app shows the email where the provider last said it is.
pub fn discard_move(
    connection: &mut Connection,
    operation: OperationId,
    now: OffsetDateTime,
) -> Result<(), StoreError> {
    let transaction = connection.transaction()?;
    transaction.execute(
        "UPDATE operations SET state = 'discarded', finished_at = ?2
         WHERE id = ?1 AND state = 'pending'",
        params![operation.0, date_text(now)?],
    )?;
    transaction.execute(
        "UPDATE emails SET shown_folder_id = outlook_folder_id
         WHERE id = (SELECT email_id FROM operations WHERE id = ?1)",
        [operation.0],
    )?;
    transaction.commit()?;
    Ok(())
}

/// How many moves of `account` are still pending.
pub fn pending_count(connection: &Connection, account: AccountId) -> Result<u64, StoreError> {
    let count: i64 = connection.query_row(
        "SELECT count(*) FROM operations o JOIN emails e ON e.id = o.email_id
         WHERE e.account_id = ?1 AND o.state = 'pending'",
        [account.0],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
}

#[cfg(test)]
mod tests;
