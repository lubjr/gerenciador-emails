//! A mailbox in memory that stands in for the provider in the sync tests,
//! so they run without the network and with failures when a test wants
//! them (RNF06).
//!
//! It holds only invented emails. Every change to a message is written to
//! the log of each folder it touches, as a provider's delta would show it:
//! a move is a removal from one folder and an arrival in the other.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};

use triador_connector_api::{
    Body, ConnectorError, ConnectorResult, DeltaCursor, DeltaPage, FolderId, MailConnector,
    MessageChange, MessageDetails, MessageId, MoveOutcome, OffsetDateTime, Sender, SystemFolder,
};
use triador_core::sensitive::Sensitive;

const ROOT: &str = "fake-root";
const INBOX: &str = "fake-inbox";
const DELETED_ITEMS: &str = "fake-deleteditems";

/// How many calls the sync made of each kind. A call that failed counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Calls {
    pub(crate) read_changes: usize,
    pub(crate) read_details: usize,
    pub(crate) system_folder: usize,
    pub(crate) count_since: usize,
    pub(crate) ensure_folder: usize,
    pub(crate) folder_parent: usize,
    pub(crate) move_message: usize,
    pub(crate) move_messages: usize,
    pub(crate) locate_messages: usize,
    pub(crate) delete_permanently: usize,
}

impl Calls {
    /// Every call, of any kind.
    pub(crate) fn total(&self) -> usize {
        self.read_changes
            + self.read_details
            + self.system_folder
            + self.count_since
            + self.ensure_folder
            + self.folder_parent
            + self.move_message
            + self.move_messages
            + self.locate_messages
            + self.delete_permanently
    }
}

/// The in-memory mailbox. Calls never wait, unless a test stalls one.
pub(crate) struct FakeMailbox {
    state: Mutex<State>,
}

struct State {
    page_size: usize,
    /// Every folder, the two system folders included.
    folders: HashMap<FolderId, Folder>,
    folders_made: usize,
    messages: HashMap<MessageId, MessageDetails>,
    /// Each folder's changes, in order, numbered by `sequence`.
    logs: HashMap<FolderId, Vec<Logged>>,
    sequence: u64,
    cursors: HashMap<String, Read>,
    expired: HashSet<String>,
    cursors_given: u64,
    calls: Calls,
    /// Calls, counted from one over every kind, that fail once.
    failures: HashMap<usize, ConnectorError>,
    /// Every call from this one on fails with `Offline`.
    offline_from: Option<usize>,
    /// This call never answers, as when the app closes while it waits.
    stall_at: Option<usize>,
    /// This move is made, then never answers, as when the app closes
    /// after the provider moved and before the app heard back.
    stall_after: Option<usize>,
    /// Emails whose details always fail, each with its error.
    broken_details: HashMap<MessageId, ConnectorError>,
    /// Emails whose next moves in a batch fail, each with its errors in
    /// order, as Graph answers one call of a `$batch`.
    failing_moves: HashMap<MessageId, Vec<ConnectorError>>,
    /// How many moves each batched move call carried.
    batch_sizes: Vec<usize>,
    /// Emails whose next locating fails, each with its errors in order.
    failing_locates: HashMap<MessageId, Vec<ConnectorError>>,
}

struct Folder {
    name: String,
    /// The folder that holds it: the top of the mailbox, or Deleted Items
    /// once the person deletes it.
    parent: FolderId,
}

struct Logged {
    sequence: u64,
    change: MessageChange,
    received_at: OffsetDateTime,
}

/// Where a cursor stands in a folder.
#[derive(Clone)]
enum Read {
    /// The first read: what was in the folder when it started.
    Start {
        folder: FolderId,
        since: Option<OffsetDateTime>,
        present: Vec<MessageChange>,
        next: usize,
        /// The last logged change the first read already covers.
        covered: u64,
    },
    /// Changes logged after `after`.
    Log {
        folder: FolderId,
        since: Option<OffsetDateTime>,
        after: u64,
    },
}

impl Default for FakeMailbox {
    fn default() -> Self {
        let top = |name: &str| Folder {
            name: name.to_owned(),
            parent: FolderId::new(ROOT),
        };
        let folders = HashMap::from([
            (FolderId::new(INBOX), top("Inbox")),
            (FolderId::new(DELETED_ITEMS), top("Deleted Items")),
        ]);
        let logs = folders.keys().map(|id| (id.clone(), Vec::new())).collect();
        Self {
            state: Mutex::new(State {
                page_size: 10,
                folders,
                folders_made: 0,
                messages: HashMap::new(),
                logs,
                sequence: 0,
                cursors: HashMap::new(),
                expired: HashSet::new(),
                cursors_given: 0,
                calls: Calls::default(),
                failures: HashMap::new(),
                offline_from: None,
                stall_at: None,
                stall_after: None,
                broken_details: HashMap::new(),
                failing_moves: HashMap::new(),
                batch_sizes: Vec::new(),
                failing_locates: HashMap::new(),
            }),
        }
    }
}

impl FakeMailbox {
    /// The inbox's ID, without counting a call.
    pub(crate) fn inbox(&self) -> FolderId {
        FolderId::new(INBOX)
    }

    /// The Deleted Items folder's ID, without counting a call.
    pub(crate) fn deleted_items(&self) -> FolderId {
        FolderId::new(DELETED_ITEMS)
    }

    /// The emails in `folder` now, sorted.
    pub(crate) fn emails_in(&self, folder: &FolderId) -> Vec<MessageId> {
        let mut emails: Vec<MessageId> = self
            .lock()
            .messages
            .values()
            .filter(|email| &email.folder == folder)
            .map(|email| email.id.clone())
            .collect();
        emails.sort();
        emails
    }

    /// How many changes each delta page holds at most.
    pub(crate) fn set_page_size(&self, size: usize) {
        assert!(size > 0, "a delta page holds at least one change");
        self.lock().page_size = size;
    }

    /// Makes a folder as the person would, without counting a call.
    pub(crate) fn add_folder(&self, name: &str) -> FolderId {
        self.lock().folder(name)
    }

    /// The person renames a folder. It keeps its ID.
    pub(crate) fn rename_folder(&self, id: &FolderId, name: &str) {
        let mut state = self.lock();
        let folder = state.folders.get_mut(id).expect("the folder exists");
        folder.name = name.to_owned();
    }

    /// The person deletes a folder in Outlook, which moves it into Deleted
    /// Items with its emails. It keeps its ID.
    pub(crate) fn delete_folder(&self, id: &FolderId) {
        let mut state = self.lock();
        let folder = state.folders.get_mut(id).expect("the folder exists");
        folder.parent = FolderId::new(DELETED_ITEMS);
    }

    /// The folder and its emails are gone for good, as after emptying
    /// Deleted Items.
    pub(crate) fn purge_folder(&self, id: &FolderId) {
        let mut state = self.lock();
        state.folders.remove(id).expect("the folder exists");
        let inside: Vec<MessageId> = state
            .messages
            .values()
            .filter(|email| &email.folder == id)
            .map(|email| email.id.clone())
            .collect();
        for email in inside {
            state.messages.remove(&email);
        }
    }

    /// How many folders called `name` the top of the mailbox has.
    pub(crate) fn folders_named(&self, name: &str) -> usize {
        self.lock()
            .folders
            .values()
            .filter(|folder| folder.parent.as_str() == ROOT && folder.name == name)
            .count()
    }

    /// A new email arrives in its folder.
    pub(crate) fn deliver(&self, email: MessageDetails) {
        let mut state = self.lock();
        assert!(
            state.folders.contains_key(&email.folder),
            "the email's folder exists in the mailbox"
        );
        assert!(
            !state.messages.contains_key(&email.id),
            "each email arrives once"
        );
        let id = email.id.clone();
        let folder = email.folder.clone();
        state.messages.insert(id.clone(), email);
        state.arrive(&id, &folder);
    }

    /// The person moves an email in Outlook, without counting a call.
    pub(crate) fn move_by_person(&self, id: &MessageId, folder: &FolderId) {
        let mut state = self.lock();
        assert!(state.folders.contains_key(folder), "the folder exists");
        state.move_to(id, folder).expect("the email exists");
    }

    /// The email disappears, as when the person deletes it for good.
    pub(crate) fn remove(&self, id: &MessageId) {
        self.lock().delete(id).expect("the email exists");
    }

    /// Where the email is now, if it still exists.
    pub(crate) fn folder_of(&self, id: &MessageId) -> Option<FolderId> {
        self.lock()
            .messages
            .get(id)
            .map(|email| email.folder.clone())
    }

    /// Call `call`, counted from one over every kind, fails once with
    /// `error`, such as a 429 with its wait.
    pub(crate) fn fail_at(&self, call: usize, error: ConnectorError) {
        self.lock().failures.insert(call, error);
    }

    /// Every call from `call` on fails with `Offline`, until
    /// [`FakeMailbox::reconnect`].
    pub(crate) fn offline_from(&self, call: usize) {
        self.lock().offline_from = Some(call);
    }

    /// Call `call`, counted from one over every kind, never answers: a test
    /// polls the sync until it waits there, then drops it, as when the app
    /// closes in the middle.
    pub(crate) fn stall_at(&self, call: usize) {
        self.lock().stall_at = Some(call);
    }

    /// Call `call`, counted from one over every kind, does its work and then
    /// never answers. Only moves honour it.
    pub(crate) fn stall_after(&self, call: usize) {
        self.lock().stall_after = Some(call);
    }

    /// The details of `id` fail with `error` in every read, while the other
    /// emails of the same call read fine.
    /// The next move of `id` in a batch fails with `error`, once. Called
    /// again, the errors come in order.
    pub(crate) fn fail_move(&self, id: &MessageId, error: ConnectorError) {
        self.lock()
            .failing_moves
            .entry(id.clone())
            .or_default()
            .push(error);
    }

    /// The next locating of `id` fails with `error`, once. Called again,
    /// the errors come in order.
    pub(crate) fn fail_locate(&self, id: &MessageId, error: ConnectorError) {
        self.lock()
            .failing_locates
            .entry(id.clone())
            .or_default()
            .push(error);
    }

    /// How many moves each batched move call carried, in order.
    pub(crate) fn batch_sizes(&self) -> Vec<usize> {
        self.lock().batch_sizes.clone()
    }

    pub(crate) fn break_details(&self, id: &MessageId, error: ConnectorError) {
        self.lock().broken_details.insert(id.clone(), error);
    }

    /// The connection is back.
    pub(crate) fn reconnect(&self) {
        self.lock().offline_from = None;
    }

    /// Every cursor given so far expires: a read from one of them answers
    /// `CursorExpired`.
    pub(crate) fn expire_cursors(&self) {
        let mut state = self.lock();
        let given: Vec<String> = state.cursors.drain().map(|(token, _)| token).collect();
        state.expired.extend(given);
    }

    /// The calls made so far.
    pub(crate) fn calls(&self) -> Calls {
        self.lock().calls
    }

    /// Counts a call of `kind`, then fails or stalls it as the test
    /// programmed. The lock is let go before a stall.
    async fn begin(&self, kind: fn(&mut Calls) -> &mut usize) -> ConnectorResult<()> {
        let stalled = {
            let mut state = self.lock();
            state.call(kind)?;
            state.stall_at == Some(state.calls.total())
        };
        if stalled {
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("no test panicked holding the mailbox")
    }
}

impl State {
    /// Counts the call, then fails it if the test programmed that.
    fn call(&mut self, kind: fn(&mut Calls) -> &mut usize) -> ConnectorResult<()> {
        *kind(&mut self.calls) += 1;
        let number = self.calls.total();
        if self.offline_from.is_some_and(|from| number >= from) {
            return Err(ConnectorError::Offline);
        }
        match self.failures.remove(&number) {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// The folder called `name` at the top of the mailbox, made when there
    /// is none. Names match without regard to case, as in Outlook.
    fn folder(&mut self, name: &str) -> FolderId {
        let found = self.folders.iter().find(|(_, folder)| {
            folder.parent.as_str() == ROOT && folder.name.eq_ignore_ascii_case(name)
        });
        if let Some((id, _)) = found {
            return id.clone();
        }
        self.folders_made += 1;
        let id = FolderId::new(format!("fake-folder-{}", self.folders_made));
        let folder = Folder {
            name: name.to_owned(),
            parent: FolderId::new(ROOT),
        };
        self.folders.insert(id.clone(), folder);
        self.logs.insert(id.clone(), Vec::new());
        id
    }

    fn log(&mut self, folder: &FolderId, change: MessageChange, received_at: OffsetDateTime) {
        self.sequence += 1;
        let sequence = self.sequence;
        self.logs
            .get_mut(folder)
            .expect("every folder has a log")
            .push(Logged {
                sequence,
                change,
                received_at,
            });
    }

    fn arrive(&mut self, id: &MessageId, folder: &FolderId) {
        let received_at = self.messages[id].received_at;
        let change = MessageChange::Present {
            id: id.clone(),
            folder: folder.clone(),
        };
        self.log(folder, change, received_at);
    }

    fn move_to(&mut self, id: &MessageId, folder: &FolderId) -> ConnectorResult<MoveOutcome> {
        let email = self.messages.get_mut(id).ok_or(ConnectorError::NotFound)?;
        if &email.folder == folder {
            return Ok(MoveOutcome::AlreadyThere);
        }
        let from = std::mem::replace(&mut email.folder, folder.clone());
        let received_at = email.received_at;
        self.log(
            &from,
            MessageChange::Removed { id: id.clone() },
            received_at,
        );
        self.arrive(id, folder);
        Ok(MoveOutcome::Moved)
    }

    fn delete(&mut self, id: &MessageId) -> ConnectorResult<()> {
        let email = self.messages.remove(id).ok_or(ConnectorError::NotFound)?;
        let change = MessageChange::Removed { id: id.clone() };
        self.log(&email.folder, change, email.received_at);
        Ok(())
    }

    fn start(&self, folder: &FolderId, since: Option<OffsetDateTime>) -> Read {
        let mut present: Vec<&MessageDetails> = self
            .messages
            .values()
            .filter(|email| &email.folder == folder && is_since(email.received_at, since))
            .collect();
        present.sort_by(|a, b| (a.received_at, &a.id).cmp(&(b.received_at, &b.id)));
        Read::Start {
            folder: folder.clone(),
            since,
            present: present
                .into_iter()
                .map(|email| MessageChange::Present {
                    id: email.id.clone(),
                    folder: folder.clone(),
                })
                .collect(),
            next: 0,
            covered: self.sequence,
        }
    }

    /// One page from `read`, and where the next one starts.
    fn page(&self, read: &Read) -> (Vec<MessageChange>, Read, bool) {
        match read {
            Read::Start {
                folder,
                since,
                present,
                next,
                covered,
            } => {
                let end = (next + self.page_size).min(present.len());
                let changes = present[*next..end].to_vec();
                if end < present.len() {
                    let mut rest = read.clone();
                    if let Read::Start { next, .. } = &mut rest {
                        *next = end;
                    }
                    (changes, rest, true)
                } else {
                    let log = Read::Log {
                        folder: folder.clone(),
                        since: *since,
                        after: *covered,
                    };
                    (changes, log, false)
                }
            }
            Read::Log {
                folder,
                since,
                after,
            } => {
                let pending: Vec<&Logged> = self.logs[folder]
                    .iter()
                    .filter(|logged| logged.sequence > *after)
                    .filter(|logged| match logged.change {
                        MessageChange::Removed { .. } => true,
                        MessageChange::Present { .. } => is_since(logged.received_at, *since),
                    })
                    .collect();
                let taken = &pending[..self.page_size.min(pending.len())];
                let last = taken.last().map_or(*after, |logged| logged.sequence);
                let changes = taken.iter().map(|logged| logged.change.clone()).collect();
                let next = Read::Log {
                    folder: folder.clone(),
                    since: *since,
                    after: last,
                };
                (changes, next, pending.len() > taken.len())
            }
        }
    }

    fn give_cursor(&mut self, read: Read) -> DeltaCursor {
        self.cursors_given += 1;
        let token = format!("fake-cursor-{}", self.cursors_given);
        self.cursors.insert(token.clone(), read);
        DeltaCursor::new(token)
    }
}

fn is_since(received_at: OffsetDateTime, since: Option<OffsetDateTime>) -> bool {
    since.is_none_or(|since| received_at >= since)
}

impl MailConnector for FakeMailbox {
    async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
        since: Option<OffsetDateTime>,
    ) -> ConnectorResult<DeltaPage> {
        self.begin(|calls| &mut calls.read_changes).await?;
        let mut state = self.lock();
        if !state.folders.contains_key(folder) {
            return Err(ConnectorError::NotFound);
        }
        let read = match cursor {
            None => state.start(folder, since),
            Some(cursor) if state.expired.contains(cursor.as_str()) => {
                return Err(ConnectorError::CursorExpired);
            }
            Some(cursor) => state
                .cursors
                .get(cursor.as_str())
                .cloned()
                .ok_or_else(|| ConnectorError::Unexpected("a cursor it never gave".into()))?,
        };
        let (changes, next, has_more) = state.page(&read);
        let cursor = state.give_cursor(next);
        Ok(DeltaPage {
            changes,
            cursor,
            has_more,
        })
    }

    async fn read_details(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<MessageDetails>>> {
        self.begin(|calls| &mut calls.read_details).await?;
        let state = self.lock();
        Ok(messages
            .iter()
            .map(|id| {
                if let Some(error) = state.broken_details.get(id) {
                    return Err(error.clone());
                }
                state
                    .messages
                    .get(id)
                    .cloned()
                    .ok_or(ConnectorError::NotFound)
            })
            .collect())
    }

    async fn system_folder(&self, folder: SystemFolder) -> ConnectorResult<FolderId> {
        self.begin(|calls| &mut calls.system_folder).await?;
        Ok(FolderId::new(match folder {
            SystemFolder::Inbox => INBOX,
            SystemFolder::DeletedItems => DELETED_ITEMS,
        }))
    }

    async fn count_since(&self, folder: &FolderId, since: OffsetDateTime) -> ConnectorResult<u64> {
        self.begin(|calls| &mut calls.count_since).await?;
        let state = self.lock();
        if !state.folders.contains_key(folder) {
            return Err(ConnectorError::NotFound);
        }
        let count = state
            .messages
            .values()
            .filter(|email| &email.folder == folder && email.received_at >= since)
            .count();
        Ok(u64::try_from(count).expect("a test mailbox is small"))
    }

    async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        self.begin(|calls| &mut calls.ensure_folder).await?;
        let mut state = self.lock();
        Ok(state.folder(name))
    }

    async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        self.begin(|calls| &mut calls.move_message).await?;
        let (outcome, stalled) = {
            let mut state = self.lock();
            if !state.folders.contains_key(folder) {
                return Err(ConnectorError::NotFound);
            }
            let outcome = state.move_to(message, folder);
            (outcome, state.stall_after == Some(state.calls.total()))
        };
        if stalled {
            std::future::pending::<()>().await;
        }
        outcome
    }

    async fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> ConnectorResult<Vec<ConnectorResult<MoveOutcome>>> {
        self.begin(|calls| &mut calls.move_messages).await?;
        let (results, stalled) = {
            let mut state = self.lock();
            state.batch_sizes.push(moves.len());
            let results = moves
                .iter()
                .map(|(message, folder)| {
                    if let Some(errors) = state.failing_moves.get_mut(message)
                        && !errors.is_empty()
                    {
                        return Err(errors.remove(0));
                    }
                    if !state.folders.contains_key(folder) {
                        return Err(ConnectorError::NotFound);
                    }
                    state.move_to(message, folder)
                })
                .collect();
            (results, state.stall_after == Some(state.calls.total()))
        };
        if stalled {
            std::future::pending::<()>().await;
        }
        Ok(results)
    }

    async fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<FolderId>>> {
        self.begin(|calls| &mut calls.locate_messages).await?;
        let mut state = self.lock();
        Ok(messages
            .iter()
            .map(|message| {
                if let Some(errors) = state.failing_locates.get_mut(message)
                    && !errors.is_empty()
                {
                    return Err(errors.remove(0));
                }
                state
                    .messages
                    .get(message)
                    .map(|email| email.folder.clone())
                    .ok_or(ConnectorError::NotFound)
            })
            .collect())
    }

    async fn folder_parent(&self, folder: &FolderId) -> ConnectorResult<FolderId> {
        self.begin(|calls| &mut calls.folder_parent).await?;
        let state = self.lock();
        state
            .folders
            .get(folder)
            .map(|folder| folder.parent.clone())
            .ok_or(ConnectorError::NotFound)
    }

    #[cfg(feature = "permanent-delete")]
    async fn delete_permanently(&self, message: &MessageId) -> ConnectorResult<()> {
        self.begin(|calls| &mut calls.delete_permanently).await?;
        let mut state = self.lock();
        state.delete(message)
    }
}

/// An invented email in `folder`, with no real sender, subject or body.
pub(crate) fn invented_email(
    id: &str,
    folder: &FolderId,
    received_at: OffsetDateTime,
) -> MessageDetails {
    MessageDetails {
        id: MessageId::new(id),
        folder: folder.clone(),
        subject: Sensitive::new(format!("Assunto inventado {id}")),
        from: Sensitive::new(Some(Sender {
            name: "Loja Inventada".into(),
            address: "loja@exemplo.com.br".into(),
        })),
        received_at,
        preview: Sensitive::new("Começo inventado".into()),
        has_attachments: false,
        body: Sensitive::new(Body {
            is_html: false,
            content: "Corpo inventado".into(),
        }),
        web_link: Sensitive::new("https://exemplo.invalid/".into()),
        size: Some(1200),
        list_unsubscribe: Sensitive::new(None),
        precedence: Sensitive::new(None),
        authentication_results: Sensitive::new(vec!["spf=pass".into()]),
    }
}

mod tests;
