//! The first organization: on first use, the inbox's emails of the last 30
//! days are read page by page and each one goes through the sorting, with
//! progress and a pause, while the person keeps using the mailbox (RF03,
//! D16, D29).
//!
//! The read is the inbox's first delta read, limited to those days, with a
//! cursor of its own: when it ends, its cursor becomes the inbox's and the
//! inbox is synced like any other folder from there. Older emails are never
//! read. While it runs, the round leaves the inbox alone. While it is
//! paused, the round reads the inbox's emails that arrived since it
//! started, so the inbox keeps up and only the sorting of the older ones
//! waits (D29). When it goes on, those emails come back as known ones and
//! nothing is added twice. Nothing here logs.

use std::future::Future;
use std::time::Duration;

use triador_connector_api::{ConnectorError, MailConnector, MessageDetails, OffsetDateTime};
use triador_store::first_organization::{self, OrganizationState, Progress};
use triador_store::mirror::{self, AccountId, FolderRole, Page};
use triador_store::{Connection, StoreError};

use crate::round::{SyncError, read_new_details};

/// How many days back the first organization reads, unless the
/// configuration says otherwise.
pub const DEFAULT_DAYS: u32 = 30;

/// The sorting each email of the first organization goes through. In M2 it
/// keeps every email in the inbox ([`KeepInInbox`]); the triage engine of
/// M3 takes its place.
pub trait Triage {
    /// The folder `email` goes to, or `None` to keep it in the inbox.
    fn place(&self, email: &MessageDetails) -> impl Future<Output = Option<FolderRole>> + Send;
}

/// Keeps every email in the inbox.
#[derive(Clone, Copy, Debug, Default)]
pub struct KeepInInbox;

impl Triage for KeepInInbox {
    async fn place(&self, _email: &MessageDetails) -> Option<FolderRole> {
        None
    }
}

/// What one run of the first organization did, in counts only, and where
/// it stands now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrganizationRun {
    /// The progress after the run.
    pub progress: Progress,
    /// Inbox pages saved.
    pub pages: u32,
    /// Emails the sorting sent to another folder, now in the queue.
    pub queued_moves: u32,
    /// New emails whose details failed on their own. They stay out of the
    /// mirror, untouched in the mailbox.
    pub failed_details: u32,
}

/// Runs the first organization of `account` until it finishes, is paused,
/// or the provider stops it.
///
/// The first run starts it: `days` back from `now`, with the total the
/// provider counts for those days. Later runs go on from the stored cursor.
/// A pause takes effect after the page in progress. The moves the sorting
/// asks for go to the operation queue, which runs after.
pub async fn organize<C: MailConnector, T: Triage>(
    connector: &C,
    triage: &T,
    connection: &mut Connection,
    account: AccountId,
    now: OffsetDateTime,
    days: u32,
) -> Result<OrganizationRun, SyncError> {
    let inbox = mirror::folder(connection, account, FolderRole::Inbox)?
        .ok_or(SyncError::Store(StoreError::UnknownFolder))?;
    let started = match first_organization::progress(connection, account)? {
        Some(progress) => progress,
        None => {
            let since = now - Duration::from_secs(u64::from(days) * 24 * 60 * 60);
            let total = connector.count_since(&inbox, since).await?;
            first_organization::start(connection, account, since, now, total)?
        }
    };
    let mut run = OrganizationRun {
        progress: started,
        pages: 0,
        queued_moves: 0,
        failed_details: 0,
    };
    let mut from_start = false;
    loop {
        run.progress = first_organization::progress(connection, account)?.unwrap_or(started);
        if run.progress.state != OrganizationState::Running {
            return Ok(run);
        }
        let stored = first_organization::cursor(connection, account)?;
        let cursor = if from_start { None } else { stored };
        let since = cursor.is_none().then_some(started.since);
        let page = match connector.read_changes(&inbox, cursor.as_ref(), since).await {
            // Read again from the start: emails already sorted are known,
            // so none is sorted twice.
            Err(ConnectorError::CursorExpired) if cursor.is_some() && !from_start => {
                from_start = true;
                continue;
            }
            other => other?,
        };
        from_start = false;
        let read = read_new_details(connector, connection, account, &page.changes).await?;
        run.failed_details += read.failed;
        let mut moves = Vec::new();
        for email in &read.details {
            if email.folder != inbox {
                continue;
            }
            if let Some(role) = triage.place(email).await
                && role != FolderRole::Inbox
            {
                moves.push((email.id.clone(), role));
            }
        }
        run.queued_moves += u32::try_from(moves.len()).unwrap_or(u32::MAX);
        let has_more = page.has_more;
        let saved = Page {
            folder: FolderRole::Inbox,
            new_messages: read.details,
            changes: page.changes,
            cursor: page.cursor,
        };
        first_organization::save_page(connection, account, &saved, &moves, now)?;
        run.pages += 1;
        if !has_more {
            first_organization::finish(connection, account)?;
            run.progress = first_organization::progress(connection, account)?.unwrap_or(started);
            return Ok(run);
        }
    }
}

#[cfg(test)]
mod tests;
