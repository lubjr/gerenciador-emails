//! One sync round: every followed folder read by delta into the mirror,
//! page by page, so the database ends as the mailbox is and a round cut
//! short anywhere loses nothing (RF02, RNF06, Arq 5.3).
//!
//! Each page is saved with its cursor before the next one is asked for. A
//! round that stops, for a dropped connection or because the app closed,
//! leaves the database as it was after the last saved page, and the next
//! round goes on from there.
//!
//! Nothing here logs, and the summaries hold only counts.

use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::time::Duration;

use triador_ai::Classifier;
use triador_connector_api::{
    ConnectorError, DeltaCursor, FolderId, MailConnector, MessageChange, MessageDetails, MessageId,
    OffsetDateTime,
};
use triador_store::classifications::{self, Classified};
use triador_store::first_organization;
use triador_store::mirror::{self, AccountId, FolderRole, Page};
use triador_store::{Connection, StoreError};

use crate::queue::Sleep;
use crate::triage::{Engine, ToSort, Triage, TriageSummary};

/// What a round did, in counts only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoundSummary {
    /// Each folder that was read, in the order of [`FolderRole::ALL`].
    pub folders: Vec<(FolderRole, FolderSummary)>,
    /// Followed folders with no provider ID saved yet (M2-07 makes them).
    pub not_set_up: Vec<FolderRole>,
    /// Followed folders the provider no longer has, such as one the person
    /// deleted. The round goes on with the others.
    pub gone: Vec<FolderRole>,
    /// Whether the inbox was left to the first organization, which was
    /// running and reads and sorts it. A paused one leaves it to the round
    /// for the emails that arrived since it started.
    pub inbox_left_to_first_organization: bool,
    /// What the triage did with the inbox's new emails.
    pub triage: TriageSummary,
}

/// What a round did in one folder, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FolderSummary {
    /// Delta pages saved.
    pub pages: u32,
    /// Calls for the details of new emails, at most one a page.
    pub detail_reads: u32,
    /// Emails added to the mirror.
    pub added: u32,
    /// Emails whose provider folder changed.
    pub moved: u32,
    /// Emails marked as outside the followed folders.
    pub left: u32,
    /// Changes skipped: about an email that was gone before its details
    /// could be read, or whose details failed.
    pub unknown: u32,
    /// New emails whose details failed on their own, such as an answer the
    /// connector could not read. They stay out of the mirror, untouched in
    /// the mailbox, and the round goes on: the same error would come back
    /// every round and hold the folder forever.
    pub failed_details: u32,
    /// Whether the cursor had expired, so the folder was read again from
    /// the start.
    pub read_again: bool,
}

/// Why a round stopped. Every page saved before it stays saved.
#[derive(Debug)]
pub enum SyncError {
    /// The provider could not be reached. The next round goes on.
    Offline,
    /// The provider asked to slow down for longer than the connector waits
    /// by itself. Wait `retry_after`, when it says, before the next round.
    RateLimited {
        /// How long the provider asked to wait, when it said.
        retry_after: Option<Duration>,
    },
    /// The person has to sign in again. No round can work before that, so
    /// the caller must not start another one until they do.
    SignInNeeded,
    /// The provider answered something this round does not handle.
    Provider(ConnectorError),
    /// The database failed.
    Store(StoreError),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Offline => {
                f.write_str("the sync stopped: the mail provider could not be reached")
            }
            Self::RateLimited { .. } => {
                f.write_str("the sync stopped: the mail provider asked to slow down")
            }
            Self::SignInNeeded => {
                f.write_str("the sync stopped: the mail account has to be signed in again")
            }
            Self::Provider(error) => write!(f, "the sync stopped: {error}"),
            Self::Store(error) => write!(f, "the sync stopped: {error}"),
        }
    }
}

impl Error for SyncError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Provider(error) => Some(error),
            Self::Store(error) => Some(error),
            _ => None,
        }
    }
}

impl From<StoreError> for SyncError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<ConnectorError> for SyncError {
    fn from(error: ConnectorError) -> Self {
        match error {
            ConnectorError::Offline => Self::Offline,
            ConnectorError::RateLimited { retry_after } => Self::RateLimited { retry_after },
            ConnectorError::SignInNeeded => Self::SignInNeeded,
            other => Self::Provider(other),
        }
    }
}

/// Reads every followed folder of `account` into the mirror.
///
/// `since` limits a folder's first read, and a read again after its cursor
/// expired, to the emails that arrived at or after it, such as the 30 days
/// of the first organization. A stored cursor already carries its limit.
///
/// While the first organization runs, the inbox is left to it, so no
/// email there goes in without being sorted. Otherwise each inbox page
/// goes in with the classifications of its new emails and their moves
/// (M3-13); what the triage could not finish stays pending.
///
/// The round stops at the first error that stops the provider or the
/// database, with every page before it saved. A folder the provider no
/// longer has is skipped and listed in [`RoundSummary::gone`].
pub async fn sync_folders<C, A, S>(
    connector: &C,
    triage: &Triage<A, S>,
    connection: &mut Connection,
    account: AccountId,
    since: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> Result<RoundSummary, SyncError>
where
    C: MailConnector,
    A: Classifier + Sync,
    S: Sleep + Sync,
{
    let mut summary = RoundSummary::default();
    let first_organization_runs = first_organization::holds_the_inbox(connection, account)?;
    // A paused first organization keeps the inbox's older emails: the inbox
    // is read only from when it started (D29).
    let inbox_since = first_organization::new_emails_since(connection, account)?;
    for role in FolderRole::ALL {
        if role == FolderRole::Inbox && first_organization_runs {
            summary.inbox_left_to_first_organization = true;
            continue;
        }
        let since = match inbox_since {
            Some(started) if role == FolderRole::Inbox => Some(started),
            _ => since,
        };
        let Some(folder) = mirror::folder(connection, account, role)? else {
            summary.not_set_up.push(role);
            continue;
        };
        let mut reader = FolderReader {
            connector,
            triage,
            connection: &mut *connection,
            account,
            role,
            folder,
            since,
            now,
            sorted: TriageSummary::default(),
        };
        let result = reader.sync().await;
        summary.triage.add(reader.sorted);
        match result {
            Ok(folder) => summary.folders.push((role, folder)),
            Err(Stop::Gone) => summary.gone.push(role),
            Err(Stop::Round(error)) => return Err(error),
        }
    }
    Ok(summary)
}

/// Why one folder's read ended early.
enum Stop {
    /// The provider no longer has the folder.
    Gone,
    /// The whole round stops.
    Round(SyncError),
}

impl From<SyncError> for Stop {
    fn from(error: SyncError) -> Self {
        Self::Round(error)
    }
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Self::Round(error.into())
    }
}

impl From<ConnectorError> for Stop {
    fn from(error: ConnectorError) -> Self {
        match error {
            ConnectorError::NotFound => Self::Gone,
            other => Self::Round(other.into()),
        }
    }
}

struct FolderReader<'a, C, A, S> {
    connector: &'a C,
    triage: &'a Triage<A, S>,
    connection: &'a mut Connection,
    account: AccountId,
    role: FolderRole,
    folder: FolderId,
    since: Option<OffsetDateTime>,
    now: OffsetDateTime,
    sorted: TriageSummary,
}

impl<C, A, S> FolderReader<'_, C, A, S>
where
    C: MailConnector,
    A: Classifier + Sync,
    S: Sleep + Sync,
{
    async fn sync(&mut self) -> Result<FolderSummary, Stop> {
        let mut summary = FolderSummary::default();
        let stored = mirror::cursor(self.connection, self.account, self.role)?;
        match self.read(stored.as_ref(), &mut summary).await {
            Err(Stop::Round(SyncError::Provider(ConnectorError::CursorExpired))) => {
                summary.read_again = true;
                self.read_again(&mut summary).await?;
            }
            other => other?,
        }
        Ok(summary)
    }

    /// Reads from `cursor` until the folder is up to date, saving each page
    /// with the cursor it came with.
    async fn read(
        &mut self,
        mut cursor: Option<&DeltaCursor>,
        summary: &mut FolderSummary,
    ) -> Result<(), Stop> {
        let mut next;
        loop {
            let since = if cursor.is_none() { self.since } else { None };
            let page = self
                .connector
                .read_changes(&self.folder, cursor, since)
                .await?;
            let new_messages = self.new_details(&page.changes, summary).await?;
            let classified = self.sort(&new_messages).await?;
            self.save(
                new_messages,
                page.changes,
                page.cursor.clone(),
                &classified,
                summary,
            )?;
            if !page.has_more {
                return Ok(());
            }
            next = page.cursor;
            cursor = Some(&next);
        }
    }

    /// The cursor expired: reads the folder again from the start, then marks
    /// as outside what did not come back.
    ///
    /// Until the read ends, each page is saved with the expired cursor, so a
    /// round cut short here starts the read again from the start. Only the
    /// last page saves the new cursor, after the marks, so a cut between the
    /// two is read again too. If this read's own cursor expires, the round
    /// stops, and the next one starts it again.
    async fn read_again(&mut self, summary: &mut FolderSummary) -> Result<(), Stop> {
        let expired = mirror::cursor(self.connection, self.account, self.role)?;
        let mut still_there = HashSet::new();
        let mut cursor: Option<DeltaCursor> = None;
        loop {
            let since = if cursor.is_none() { self.since } else { None };
            let page = self
                .connector
                .read_changes(&self.folder, cursor.as_ref(), since)
                .await?;
            for change in &page.changes {
                match change {
                    MessageChange::Present { id, .. } => still_there.insert(id.clone()),
                    MessageChange::Removed { id } => still_there.remove(id),
                };
            }
            let new_messages = self.new_details(&page.changes, summary).await?;
            let classified = self.sort(&new_messages).await?;
            if page.has_more {
                let keep = expired.clone().unwrap_or_else(|| page.cursor.clone());
                self.save(new_messages, page.changes, keep, &classified, summary)?;
                cursor = Some(page.cursor);
                continue;
            }
            summary.left += mirror::mark_missing_outside(
                self.connection,
                self.account,
                self.role,
                &still_there,
                self.since,
            )?;
            self.save(
                new_messages,
                page.changes,
                page.cursor,
                &classified,
                summary,
            )?;
            return Ok(());
        }
    }

    /// The triage of the page's new emails that arrived in the inbox. The
    /// other folders' emails, and the inbox's while the first organization
    /// holds it, are not sorted here.
    async fn sort(&mut self, new_messages: &[MessageDetails]) -> Result<Vec<Classified>, Stop> {
        if self.role != FolderRole::Inbox {
            return Ok(Vec::new());
        }
        let emails: Vec<ToSort> = new_messages
            .iter()
            .filter(|email| email.folder == self.folder)
            .map(ToSort::from_details)
            .collect();
        if emails.is_empty() {
            return Ok(Vec::new());
        }
        let engine = Engine::load(self.connection, self.account)?;
        let sorted = self.triage.sort(&engine, emails).await;
        self.sorted.add(sorted.summary);
        Ok(sorted.classified)
    }

    async fn new_details(
        &mut self,
        changes: &[MessageChange],
        summary: &mut FolderSummary,
    ) -> Result<Vec<MessageDetails>, Stop> {
        let read = read_new_details(self.connector, self.connection, self.account, changes)
            .await
            .map_err(Stop::Round)?;
        summary.detail_reads += u32::from(read.asked);
        summary.failed_details += read.failed;
        Ok(read.details)
    }

    fn save(
        &mut self,
        new_messages: Vec<MessageDetails>,
        changes: Vec<MessageChange>,
        cursor: DeltaCursor,
        classified: &[Classified],
        summary: &mut FolderSummary,
    ) -> Result<(), Stop> {
        let page = Page {
            folder: self.role,
            new_messages,
            changes,
            cursor,
        };
        let (saved, _) =
            classifications::save_page(self.connection, self.account, &page, classified, self.now)?;
        summary.pages += 1;
        summary.added += saved.added;
        summary.moved += saved.moved;
        summary.left += saved.left;
        summary.unknown += saved.unknown;
        Ok(())
    }
}

/// The details a page needed.
pub(crate) struct NewDetails {
    /// The details read, one per new email still there.
    pub(crate) details: Vec<MessageDetails>,
    /// Whether the provider was asked.
    pub(crate) asked: bool,
    /// New emails whose details failed on their own.
    pub(crate) failed: u32,
}

/// The details of the emails on the page the database does not have, in
/// one call. An email gone since the delta is left out: its change is
/// skipped, and a later delta shows it left. An email whose details failed
/// on their own is left out and counted. A dropped connection, a wait
/// asked by the provider or a sign-in request stop the caller, as does a
/// failure of the whole call.
pub(crate) async fn read_new_details<C: MailConnector>(
    connector: &C,
    connection: &mut Connection,
    account: AccountId,
    changes: &[MessageChange],
) -> Result<NewDetails, SyncError> {
    let mut unknown: Vec<MessageId> = Vec::new();
    for change in changes {
        if let MessageChange::Present { id, .. } = change
            && !unknown.contains(id)
            && !mirror::is_known(connection, account, id)?
        {
            unknown.push(id.clone());
        }
    }
    let mut read = NewDetails {
        details: Vec::new(),
        asked: false,
        failed: 0,
    };
    if unknown.is_empty() {
        return Ok(read);
    }
    read.asked = true;
    let answers = connector.read_details(&unknown).await?;
    if answers.len() != unknown.len() {
        return Err(SyncError::Provider(ConnectorError::Unexpected(
            "details for a different number of emails".into(),
        )));
    }
    for answer in answers {
        match answer {
            Ok(email) => read.details.push(email),
            Err(ConnectorError::NotFound) => {}
            Err(
                error @ (ConnectorError::Offline
                | ConnectorError::RateLimited { .. }
                | ConnectorError::SignInNeeded),
            ) => return Err(error.into()),
            Err(_) => read.failed += 1,
        }
    }
    Ok(read)
}

#[cfg(test)]
mod tests;
