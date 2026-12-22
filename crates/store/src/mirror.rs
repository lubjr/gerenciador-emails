//! The mirror of the mailbox: each delta page goes in at once, with its
//! cursor, so a crash never skips nor repeats an email (RF02, RNF06, Arq 5.3,
//! 8).
//!
//! Nothing is deleted here. An email that leaves the followed folders is
//! marked as outside them until a delta shows it in one again. Only the
//! delta changes the folder the provider reported; the operation queue
//! (M2-08) changes the folder the app shows, and while an operation for an
//! email is pending the delta leaves that folder alone.
//!
//! Nothing here logs, so no subject or sender can reach a log.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};
use triador_connector_api::{DeltaCursor, FolderId, MessageChange, MessageDetails, MessageId};
use triador_core::sensitive::Sensitive;

use crate::cipher::StoreError;

/// A mail account in the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AccountId(pub(crate) i64);

/// The role of a followed folder (Arq 5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FolderRole {
    /// The inbox.
    Inbox,
    /// Deleted items.
    DeletedItems,
    /// "Vale uma olhada".
    Look,
    /// "Promoções e avisos".
    Promotions,
    /// "Perigosos".
    Dangerous,
}

impl FolderRole {
    /// Every role, in the order the app lists them.
    pub const ALL: [Self; 5] = [
        Self::Inbox,
        Self::Look,
        Self::Promotions,
        Self::Dangerous,
        Self::DeletedItems,
    ];

    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::DeletedItems => "deleted",
            Self::Look => "look",
            Self::Promotions => "promotions",
            Self::Dangerous => "dangerous",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.code() == code)
    }
}

/// One delta page of a followed folder, already read: the details of the
/// emails the database did not have, the changes in the order the provider
/// sent them, and the cursor to store with them.
#[derive(Debug)]
pub struct Page {
    /// The folder the page is of.
    pub folder: FolderRole,
    /// The details of each email the database did not have.
    pub new_messages: Vec<MessageDetails>,
    /// The changes on the page.
    pub changes: Vec<MessageChange>,
    /// Where the next read of the folder starts.
    pub cursor: DeltaCursor,
}

/// What a page did, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageSummary {
    /// Emails added to the mirror.
    pub added: u32,
    /// Emails whose provider folder changed.
    pub moved: u32,
    /// Emails marked as outside the followed folders.
    pub left: u32,
    /// Changes about an email the database does not have and the page
    /// brought no details for. They are skipped.
    pub unknown: u32,
}

/// One line of a folder's list. The email's text is [`Sensitive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedEmail {
    /// The row in the database, also the key for the next page.
    pub row: i64,
    /// The email at the provider.
    pub id: MessageId,
    /// When it arrived.
    pub received_at: OffsetDateTime,
    /// The sender's name.
    pub sender_name: Sensitive<String>,
    /// The sender's address.
    pub sender_address: Sensitive<String>,
    /// The subject.
    pub subject: Sensitive<String>,
    /// Whether it has attachments.
    pub has_attachments: bool,
}

/// Where the next page of a folder's list starts: after the last email of
/// the page before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListCursor {
    received_at: String,
    row: i64,
}

impl ListedEmail {
    /// Where the page after this email starts.
    pub fn next_page(&self) -> Result<ListCursor, StoreError> {
        Ok(ListCursor {
            received_at: date_text(self.received_at)?,
            row: self.row,
        })
    }
}

/// The account, created the first time it is seen.
pub fn ensure_account(
    connection: &Connection,
    provider: &str,
    provider_account_id: &str,
) -> Result<AccountId, StoreError> {
    connection.execute(
        "INSERT INTO accounts (provider, provider_account_id) VALUES (?1, ?2)
         ON CONFLICT (provider, provider_account_id) DO NOTHING",
        params![provider, provider_account_id],
    )?;
    let id = connection.query_row(
        "SELECT id FROM accounts WHERE provider = ?1 AND provider_account_id = ?2",
        params![provider, provider_account_id],
        |row| row.get(0),
    )?;
    Ok(AccountId(id))
}

/// Records the provider's ID of the folder with `role`.
///
/// A new ID for the role, as when the person deleted the folder and the
/// app made it again, starts that folder over: its cursor is dropped, so
/// the next round reads the new folder from the start, and the emails the
/// provider had in the old one are marked as outside the followed folders.
pub fn save_folder(
    connection: &Connection,
    account: AccountId,
    role: FolderRole,
    provider_id: &FolderId,
) -> Result<(), StoreError> {
    let transaction = connection.unchecked_transaction()?;
    let before: Option<(i64, String)> = transaction
        .query_row(
            "SELECT id, provider_id FROM folders WHERE account_id = ?1 AND role = ?2",
            params![account.0, role.code()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match before {
        None => {
            transaction.execute(
                "INSERT INTO folders (account_id, role, provider_id) VALUES (?1, ?2, ?3)",
                params![account.0, role.code(), provider_id.as_str()],
            )?;
        }
        Some((_, old)) if old == provider_id.as_str() => {}
        Some((row, _)) => {
            transaction.execute(
                "UPDATE folders SET provider_id = ?2 WHERE id = ?1",
                params![row, provider_id.as_str()],
            )?;
            transaction.execute("DELETE FROM delta_state WHERE folder_id = ?1", [row])?;
            transaction.execute(
                "UPDATE emails SET outside_tracked = 1
                 WHERE outlook_folder_id = ?1 AND outside_tracked = 0",
                [row],
            )?;
        }
    }
    transaction.commit()?;
    Ok(())
}

/// The stored cursor of the folder with `role`, if a page was saved.
pub fn cursor(
    connection: &Connection,
    account: AccountId,
    role: FolderRole,
) -> Result<Option<DeltaCursor>, StoreError> {
    let cursor: Option<String> = connection
        .query_row(
            "SELECT d.cursor FROM delta_state d JOIN folders f ON f.id = d.folder_id
             WHERE f.account_id = ?1 AND f.role = ?2",
            params![account.0, role.code()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(cursor.map(DeltaCursor::new))
}

/// The provider's ID of the folder with `role`, if it was saved.
pub fn folder(
    connection: &Connection,
    account: AccountId,
    role: FolderRole,
) -> Result<Option<FolderId>, StoreError> {
    let id: Option<String> = connection
        .query_row(
            "SELECT provider_id FROM folders WHERE account_id = ?1 AND role = ?2",
            params![account.0, role.code()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(id.map(FolderId::new))
}

/// After the folder with `role` was read again from the start, marks as
/// outside the followed folders every email the provider had in it that
/// the new read did not bring back. With `since`, only the emails that
/// arrived at or after it count, as only those were read. Answers how many
/// were marked.
pub fn mark_missing_outside(
    connection: &mut Connection,
    account: AccountId,
    role: FolderRole,
    still_there: &HashSet<MessageId>,
    since: Option<OffsetDateTime>,
) -> Result<u32, StoreError> {
    let transaction = connection.transaction()?;
    let folder = folder_row(&transaction, account, role)?.ok_or(StoreError::UnknownFolder)?;
    let since = since.map(date_text).transpose()?;
    let candidates: Vec<(i64, String)> = {
        let mut statement = transaction.prepare(
            "SELECT id, provider_id FROM emails
             WHERE account_id = ?1 AND outlook_folder_id = ?2 AND outside_tracked = 0
               AND (?3 IS NULL OR received_at >= ?3)",
        )?;
        statement
            .query_map(params![account.0, folder, since], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?
    };
    let mut marked = 0;
    for (row, provider_id) in candidates {
        if !still_there.contains(&MessageId::new(provider_id)) {
            transaction.execute("UPDATE emails SET outside_tracked = 1 WHERE id = ?1", [row])?;
            marked += 1;
        }
    }
    transaction.commit()?;
    Ok(marked)
}

/// Writes one page and its cursor in a single transaction: if anything
/// fails, neither an email nor the cursor is kept. Applying the same page
/// twice leaves the database as once.
pub fn apply_page(
    connection: &mut Connection,
    account: AccountId,
    page: &Page,
) -> Result<PageSummary, StoreError> {
    let transaction = connection.transaction()?;
    let summary = apply_page_in(&transaction, account, page)?;
    transaction.commit()?;
    Ok(summary)
}

/// [`apply_page`] inside a transaction the caller commits, so other writes
/// can go in with the page.
pub(crate) fn apply_page_in(
    transaction: &Transaction<'_>,
    account: AccountId,
    page: &Page,
) -> Result<PageSummary, StoreError> {
    let (folder, summary) = apply_changes_in(transaction, account, page)?;
    transaction.execute(
        "INSERT INTO delta_state (folder_id, cursor) VALUES (?1, ?2)
         ON CONFLICT (folder_id) DO UPDATE SET cursor = excluded.cursor",
        params![folder, page.cursor.as_str()],
    )?;
    Ok(summary)
}

/// The emails and changes of `page`, without its cursor, which the caller
/// keeps where it belongs. Answers the folder's row and what changed.
pub(crate) fn apply_changes_in(
    transaction: &Transaction<'_>,
    account: AccountId,
    page: &Page,
) -> Result<(i64, PageSummary), StoreError> {
    let folder = folder_row(transaction, account, page.folder)?.ok_or(StoreError::UnknownFolder)?;
    let mut summary = PageSummary::default();
    // The details were read after the delta, so they say where an email
    // added here is now better than the delta does.
    let mut added = HashSet::new();
    for message in &page.new_messages {
        if insert_email(transaction, account, message, folder)? {
            summary.added += 1;
            added.insert(message.id.as_str());
        }
    }
    for change in &page.changes {
        match change {
            MessageChange::Present { id, .. } if added.contains(id.as_str()) => {}
            MessageChange::Present { id, folder: at } => {
                // A folder the app doesn't follow: the email is outside them.
                let Some(at) = folder_row_by_provider(transaction, account, at)? else {
                    if left(transaction, account, id, folder)? {
                        summary.left += 1;
                    }
                    continue;
                };
                match present(transaction, account, id, at)? {
                    Some(true) => summary.moved += 1,
                    Some(false) => {}
                    None => summary.unknown += 1,
                }
            }
            MessageChange::Removed { id } => {
                if left(transaction, account, id, folder)? {
                    summary.left += 1;
                }
            }
        }
    }
    Ok((folder, summary))
}

/// Whether the database already has `id`.
pub fn is_known(
    connection: &Connection,
    account: AccountId,
    id: &MessageId,
) -> Result<bool, StoreError> {
    Ok(email_row(connection, account, id)?.is_some())
}

/// How many emails the app shows in each followed folder, leaving out the
/// ones outside them. Every role is listed, with zero when empty.
pub fn count_by_folder(
    connection: &Connection,
    account: AccountId,
) -> Result<Vec<(FolderRole, u64)>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT f.role, count(e.id) FROM folders f
         LEFT JOIN emails e ON e.shown_folder_id = f.id AND e.outside_tracked = 0
         WHERE f.account_id = ?1 GROUP BY f.role",
    )?;
    let counted: Vec<(String, i64)> = statement
        .query_map([account.0], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(every_role(&counted))
}

/// How many emails the provider last reported in each followed folder that
/// arrived at `since` or later, leaving out the ones outside them. Every
/// role is listed, with zero when empty.
///
/// This is the count to hold against the provider's own count of the same
/// folder and days: it goes by the folder the delta saw, not the one the
/// app shows while a move waits in the queue.
pub fn count_by_provider_folder_since(
    connection: &Connection,
    account: AccountId,
    since: OffsetDateTime,
) -> Result<Vec<(FolderRole, u64)>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT f.role, count(e.id) FROM folders f
         LEFT JOIN emails e ON e.outlook_folder_id = f.id AND e.outside_tracked = 0
                            AND e.received_at >= ?2
         WHERE f.account_id = ?1 GROUP BY f.role",
    )?;
    let counted: Vec<(String, i64)> = statement
        .query_map(params![account.0, date_text(since)?], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(every_role(&counted))
}

fn every_role(counted: &[(String, i64)]) -> Vec<(FolderRole, u64)> {
    FolderRole::ALL
        .into_iter()
        .map(|role| {
            let count = counted
                .iter()
                .find(|(code, _)| FolderRole::from_code(code) == Some(role))
                .map_or(0, |(_, count)| u64::try_from(*count).unwrap_or(0));
            (role, count)
        })
        .collect()
}

/// One page of the emails the app shows in `role`, newest first. Pass the
/// [`ListedEmail::next_page`] of the last email for the page after it.
pub fn list_folder(
    connection: &Connection,
    account: AccountId,
    role: FolderRole,
    after: Option<&ListCursor>,
    limit: u32,
) -> Result<Vec<ListedEmail>, StoreError> {
    let (after_date, after_row) = match after {
        Some(cursor) => (Some(cursor.received_at.as_str()), cursor.row),
        None => (None, 0),
    };
    let mut statement = connection.prepare(
        "SELECT e.id, e.provider_id, e.received_at, e.sender_name, e.sender_address,
                e.subject, e.has_attachments
         FROM emails e JOIN folders f ON f.id = e.shown_folder_id
         WHERE f.account_id = ?1 AND f.role = ?2 AND e.outside_tracked = 0
           AND (?3 IS NULL OR e.received_at < ?3 OR (e.received_at = ?3 AND e.id < ?4))
         ORDER BY e.received_at DESC, e.id DESC
         LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![account.0, role.code(), after_date, after_row, limit],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, bool>(6)?,
            ))
        },
    )?;
    rows.map(|row| {
        let (row, id, received_at, sender_name, sender_address, subject, has_attachments) = row?;
        Ok(ListedEmail {
            row,
            id: MessageId::new(id),
            received_at: OffsetDateTime::parse(&received_at, &Rfc3339)
                .map_err(|_| StoreError::BadDate)?,
            sender_name: Sensitive::new(sender_name),
            sender_address: Sensitive::new(sender_address),
            subject: Sensitive::new(subject),
            has_attachments,
        })
    })
    .collect()
}

/// A date as the database keeps it: UTC, to the second, so the text sorts
/// in time order.
pub(crate) fn date_text(date: OffsetDateTime) -> Result<String, StoreError> {
    date.to_offset(UtcOffset::UTC)
        .replace_nanosecond(0)
        .map_err(|_| StoreError::BadDate)?
        .format(&Rfc3339)
        .map_err(|_| StoreError::BadDate)
}

fn folder_row(
    transaction: &Transaction<'_>,
    account: AccountId,
    role: FolderRole,
) -> Result<Option<i64>, StoreError> {
    Ok(transaction
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND role = ?2",
            params![account.0, role.code()],
            |row| row.get(0),
        )
        .optional()?)
}

fn folder_row_by_provider(
    transaction: &Transaction<'_>,
    account: AccountId,
    folder: &FolderId,
) -> Result<Option<i64>, StoreError> {
    Ok(transaction
        .query_row(
            "SELECT id FROM folders WHERE account_id = ?1 AND provider_id = ?2",
            params![account.0, folder.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

fn email_row(
    connection: &Connection,
    account: AccountId,
    id: &MessageId,
) -> Result<Option<i64>, StoreError> {
    Ok(connection
        .query_row(
            "SELECT id FROM emails WHERE account_id = ?1 AND provider_id = ?2",
            params![account.0, id.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Adds an email the database did not have, with its body. An email it
/// already has is left as it is. Answers whether it was added.
///
/// The person may move an email between the delta and the read of its
/// details, so they can name a folder the app doesn't follow. The email is
/// then kept in the page's folder, marked as outside the followed ones,
/// instead of failing the page: a failed page keeps its cursor, and the
/// next round would read and fail on it again.
fn insert_email(
    transaction: &Transaction<'_>,
    account: AccountId,
    message: &MessageDetails,
    page_folder: i64,
) -> Result<bool, StoreError> {
    let (folder, outside) = match folder_row_by_provider(transaction, account, &message.folder)? {
        Some(folder) => (folder, false),
        None => (page_folder, true),
    };
    // Only an email that arrives in the inbox waits for the triage (M3-12).
    let inbox = folder_row(transaction, account, FolderRole::Inbox)?;
    let triage = (!outside && inbox == Some(folder)).then_some("pending");
    let (sender_name, sender_address) = match message.from.expose() {
        Some(sender) => (sender.name.as_str(), sender.address.as_str()),
        None => ("", ""),
    };
    let size = message
        .size
        .map(i64::try_from)
        .transpose()
        .map_err(|_| StoreError::BadSize)?;
    let authentication_results = serde_json::to_string(message.authentication_results.expose())
        .map_err(|_| StoreError::BadHeaders)?;
    let added: Option<i64> = transaction
        .query_row(
            "INSERT INTO emails (account_id, provider_id, outlook_folder_id, shown_folder_id,
                 received_at, sender_name, sender_address, subject, size, has_attachments,
                 web_link, list_unsubscribe, precedence, authentication_results, outside_tracked,
                 triage)
             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT (account_id, provider_id) DO NOTHING
             RETURNING id",
            params![
                account.0,
                message.id.as_str(),
                folder,
                date_text(message.received_at)?,
                sender_name,
                sender_address,
                message.subject.expose(),
                size,
                message.has_attachments,
                message.web_link.expose(),
                message.list_unsubscribe.expose().as_deref(),
                message.precedence.expose().as_deref(),
                authentication_results,
                outside,
                triage,
            ],
            |row| row.get(0),
        )
        .optional()?;
    let Some(email) = added else {
        return Ok(false);
    };
    let body = message.body.expose();
    transaction.execute(
        "INSERT INTO bodies (email_id, is_html, content) VALUES (?1, ?2, ?3)",
        params![email, body.is_html, body.content],
    )?;
    Ok(true)
}

/// The delta saw `id` in `folder`. The provider folder follows it, and the
/// shown folder too unless an operation for the email is pending. Answers
/// `None` for an email the database does not have, else whether the
/// provider folder changed.
fn present(
    transaction: &Transaction<'_>,
    account: AccountId,
    id: &MessageId,
    folder: i64,
) -> Result<Option<bool>, StoreError> {
    let Some(email) = email_row(transaction, account, id)? else {
        return Ok(None);
    };
    let changed = transaction.execute(
        "UPDATE emails SET outlook_folder_id = ?2, outside_tracked = 0
         WHERE id = ?1 AND (outlook_folder_id != ?2 OR outside_tracked = 1)",
        params![email, folder],
    )?;
    transaction.execute(
        "UPDATE emails SET shown_folder_id = outlook_folder_id
         WHERE id = ?1 AND shown_folder_id != outlook_folder_id
           AND NOT EXISTS (SELECT 1 FROM operations o
                           WHERE o.email_id = ?1 AND o.state = 'pending')",
        [email],
    )?;
    Ok(Some(changed > 0))
}

/// The delta of `folder` says `id` left it. The email is marked as outside
/// the followed folders only if the provider still had it in that folder:
/// another folder's delta may have already seen it arrive there. Answers
/// whether it was marked.
fn left(
    transaction: &Transaction<'_>,
    account: AccountId,
    id: &MessageId,
    folder: i64,
) -> Result<bool, StoreError> {
    let changed = transaction.execute(
        "UPDATE emails SET outside_tracked = 1
         WHERE account_id = ?1 AND provider_id = ?2 AND outlook_folder_id = ?3
           AND outside_tracked = 0",
        params![account.0, id.as_str(), folder],
    )?;
    Ok(changed > 0)
}

#[cfg(test)]
mod tests;
