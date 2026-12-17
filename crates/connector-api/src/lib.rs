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

use std::future::Future;

pub use delta::{DeltaCursor, DeltaPage, MessageChange};
pub use error::{ConnectorError, ConnectorResult};
pub use ids::{FolderId, MessageId};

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
    /// Repeatable with no side effect: it changes nothing at the provider,
    /// and reading again from the same cursor returns the same changes, plus
    /// any that happened since.
    fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
    ) -> impl Future<Output = ConnectorResult<DeltaPage>> + Send;

    /// Returns the folder called `name` at the top of the mailbox, creating
    /// it when it does not exist yet.
    ///
    /// Repeatable with no side effect: it looks the name up first, so a
    /// repeat returns the same folder and never creates a second one.
    fn ensure_folder(&self, name: &str) -> impl Future<Output = ConnectorResult<FolderId>> + Send;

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

#[cfg(test)]
mod tests;
