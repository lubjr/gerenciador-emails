//! What a delta read returns: the changes since the last read and where to
//! continue next time.

use crate::{FolderId, MessageId};

/// Where the next delta read of a folder starts.
///
/// The value is opaque: store it as it came and hand it back unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaCursor(String);

impl DeltaCursor {
    /// Wraps the provider's cursor (for Outlook, the next or delta link).
    pub fn new(cursor: impl Into<String>) -> Self {
        Self(cursor.into())
    }

    /// The cursor as the provider expects it back.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One change the provider reported for a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageChange {
    /// The message arrived in the folder, moved into it or changed there.
    Present {
        /// The message.
        id: MessageId,
        /// The folder it is in now.
        folder: FolderId,
    },
    /// The message left the folder: moved out or deleted.
    Removed {
        /// The message.
        id: MessageId,
    },
}

/// One page of changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeltaPage {
    /// The changes on this page, in the order the provider sent them.
    pub changes: Vec<MessageChange>,
    /// Where the next read starts. Store it only after the changes on this
    /// page are saved, so a crash never skips a change.
    pub cursor: DeltaCursor,
    /// `true` when more pages follow right away; `false` when the folder is
    /// up to date and `cursor` is the one to use on the next sync.
    pub has_more: bool,
}
