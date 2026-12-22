//! MailConnector port shared by every mail provider.
//!
//! The domain talks to mail only through [`MailConnector`], so it never knows
//! that Outlook exists (RNF07). A Gmail adapter later implements the same
//! trait. This crate has no network dependency; adapters bring their own.
//!
//! Every write is safe to repeat (RNF06): the operation queue may run the
//! same step twice after a crash, and each method says what a repeat does.

mod delta;
mod error;
mod ids;
mod message;

use std::future::Future;

pub use delta::{DeltaCursor, DeltaPage, MessageChange};
pub use error::{ConnectorError, ConnectorResult};
pub use ids::{FolderId, MessageId};
pub use message::{Body, MessageDetails, Sender, SystemFolder};
pub use time::OffsetDateTime;

/// The operations the app needs from a mail provider.
///
/// The returned futures are `Send`, so callers can run them on any thread of
/// a multi-threaded runtime.
pub trait MailConnector {
    /// Reads one page of changes in `folder`.
    ///
    /// Pass `None` for the first read of a folder, then the `cursor` of the
    /// page before. Keep reading while [`DeltaPage::has_more`] is `true`.
    ///
    /// `since` limits the first read to the messages that arrived at or
    /// after it, such as the last 30 days of the first organization. It is
    /// only used with no cursor: a cursor already carries the limit of the
    /// read it came from, so `since` is ignored then. Removals and read
    /// state changes can still come for older messages.
    ///
    /// Repeatable with no side effect: it changes nothing at the provider,
    /// and reading again from the same cursor returns the same changes, plus
    /// any that happened since.
    fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
        since: Option<OffsetDateTime>,
    ) -> impl Future<Output = ConnectorResult<DeltaPage>> + Send;

    /// Reads the details of each message in `messages`, and gives back one
    /// result per message, in the same order. A message that is gone gives
    /// [`ConnectorError::NotFound`] in its own place; the call fails as a
    /// whole only when the provider could not be read at all.
    ///
    /// Repeatable with no side effect: it only reads.
    fn read_details(
        &self,
        messages: &[MessageId],
    ) -> impl Future<Output = ConnectorResult<Vec<ConnectorResult<MessageDetails>>>> + Send;

    /// The ID of a folder every mailbox has, such as the inbox.
    ///
    /// Repeatable with no side effect: it only reads.
    fn system_folder(
        &self,
        folder: SystemFolder,
    ) -> impl Future<Output = ConnectorResult<FolderId>> + Send;

    /// How many messages in `folder` arrived at or after `since`.
    ///
    /// Repeatable with no side effect: it only reads.
    fn count_since(
        &self,
        folder: &FolderId,
        since: OffsetDateTime,
    ) -> impl Future<Output = ConnectorResult<u64>> + Send;

    /// Returns the folder called `name` at the top of the mailbox, creating
    /// it when it does not exist yet.
    ///
    /// Repeatable with no side effect: it looks the name up first, so a
    /// repeat returns the same folder and never creates a second one.
    fn ensure_folder(&self, name: &str) -> impl Future<Output = ConnectorResult<FolderId>> + Send;

    /// The folder that holds `folder`: the top of the mailbox for one made
    /// by [`MailConnector::ensure_folder`], or Deleted Items for one the
    /// person deleted. A folder that no longer exists answers
    /// [`ConnectorError::NotFound`]. The folder keeps its ID when the person
    /// renames it, so this still finds it.
    ///
    /// Repeatable with no side effect: it only reads.
    fn folder_parent(
        &self,
        folder: &FolderId,
    ) -> impl Future<Output = ConnectorResult<FolderId>> + Send;

    /// Moves `message` to `folder`.
    ///
    /// Repeatable with no side effect: it checks where the message is first,
    /// and a repeat answers [`MoveOutcome::AlreadyThere`] without moving
    /// anything.
    fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> impl Future<Output = ConnectorResult<MoveOutcome>> + Send;

    /// Moves each message of `moves` to its folder, in as few calls as the
    /// provider allows, and gives back one result per move, in the same
    /// order. A message that is gone gives [`ConnectorError::NotFound`] in
    /// its own place, and a move the provider asked to wait for gives
    /// [`ConnectorError::RateLimited`] there; the call fails as a whole only
    /// when the provider could not be reached at all.
    ///
    /// Repeatable with no side effect: moving a message to the folder it is
    /// already in leaves it there. It does not check where each message
    /// is: the caller asks [`MailConnector::locate_messages`] first, so a
    /// message the person moved meanwhile is left where they put it.
    fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> impl Future<Output = ConnectorResult<Vec<ConnectorResult<MoveOutcome>>>> + Send;

    /// The folder each message of `messages` is in now, in as few calls as
    /// the provider allows, one result per message in the same order. A
    /// message that is gone gives [`ConnectorError::NotFound`] in its own
    /// place; the call fails as a whole only when the provider could not
    /// be reached at all. Nothing but the folder is read.
    fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> impl Future<Output = ConnectorResult<Vec<ConnectorResult<FolderId>>>> + Send;

    /// Deletes `message` for good, without passing through Deleted Items.
    ///
    /// Exists only with the `permanent-delete` build feature, which is off
    /// by default and in every alpha build. Without it no code path can
    /// delete for good, whatever the settings say (Arq 5.6, 15 T5).
    ///
    /// Repeatable with no side effect: once the message is gone, a repeat
    /// answers [`ConnectorError::NotFound`] and deletes nothing else, so the
    /// caller treats `NotFound` here as done.
    #[cfg(feature = "permanent-delete")]
    fn delete_permanently(
        &self,
        message: &MessageId,
    ) -> impl Future<Output = ConnectorResult<()>> + Send;
}

/// What [`MailConnector::move_message`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The message was moved.
    Moved,
    /// The message was already in the folder, so nothing was sent.
    AlreadyThere,
}

/// Keeps the items inside only when the port has
/// [`MailConnector::delete_permanently`], that is, when this crate is built
/// with `permanent-delete`. An adapter wraps its `delete_permanently` in it,
/// so its impl follows the port's feature and not its own.
#[cfg(feature = "permanent-delete")]
#[macro_export]
macro_rules! with_permanent_delete {
    ($($item:tt)*) => { $($item)* };
}

/// Keeps the items inside only when the port has `delete_permanently`,
/// that is, when this crate is built with `permanent-delete`. In this
/// build it does not, so the items are dropped.
#[cfg(not(feature = "permanent-delete"))]
#[macro_export]
macro_rules! with_permanent_delete {
    ($($item:tt)*) => {};
}

#[cfg(test)]
mod tests;
